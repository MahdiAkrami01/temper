// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod app;
pub mod glyphs;
pub mod hitmap;
pub mod meta;
pub mod theme;
pub mod views;
pub mod widgets;

use anyhow::{Context, Result};
use app::App;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::Terminal;
use std::io::{self, Write};
use std::panic;
use std::time::Duration;

pub use app::TuiOutcome;

pub struct TuiOptions {
    pub dry_run: bool,
    pub verbose: bool,
    pub no_state: bool,
    pub state_loaded: bool,
    pub config_set_proxy_url: bool,
}

fn restore_terminal() {
    let _ = execute!(
        io::stdout(),
        Show,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
    let _ = io::stdout().flush();
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
        enable_raw_mode()?;
        if let Err(e) = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            Hide
        ) {
            let _ = disable_raw_mode();
            return Err(e);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn draw(frame: &mut ratatui::Frame, app: &mut App) {
    let area = frame.area();
    app.hitmap.clear();
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .split(area);
    widgets::render_header(frame, chunks[0], app);
    let sidebar_width = if app.sidebar_collapsed {
        7
    } else if area.width < 72 {
        0
    } else {
        24
    };
    let body = if sidebar_width == 0 {
        Layout::horizontal([Constraint::Min(0)]).split(chunks[1])
    } else {
        Layout::horizontal([Constraint::Length(sidebar_width), Constraint::Min(0)])
            .spacing(1)
            .split(chunks[1])
    };
    let content_area = if sidebar_width == 0 {
        body[0]
    } else {
        widgets::render_sidebar(frame, body[0], app);
        body[1]
    };
    let main = Layout::vertical([
        Constraint::Length(widgets::subtabs_height(app)),
        Constraint::Min(0),
    ])
    .split(content_area);
    widgets::render_subtabs(frame, main[0], app);
    if app.runner.is_some() {
        views::runner::render(frame, main[1], app);
    } else {
        match app.active_tab {
            app::Tab::System => views::system::render(frame, main[1], app),
            app::Tab::Setup => views::setup::render(frame, main[1], app),
            app::Tab::Services => views::services::render(frame, main[1], app),
            app::Tab::Network => views::network::render(frame, main[1], app),
            app::Tab::Logs => views::logs::render(frame, main[1], app),
            app::Tab::Tools if app.section == app::Section::Mac => {
                views::mac::render(frame, main[1], app)
            }
            app::Tab::Tools => views::tools::render(frame, main[1], app),
            app::Tab::About => views::about::render(frame, main[1], app),
        }
    }
    widgets::render_bottom(frame, chunks[2], app);
    if app.overlay.is_some() {
        widgets::render_overlay(frame, area, app);
    }
}

fn handle_event(app: &mut App, ev: Event) {
    match ev {
        Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
        Event::Paste(text) => app.handle_paste(&text),
        Event::Mouse(mouse) if !matches!(mouse.kind, MouseEventKind::Moved) => {
            app.handle_mouse(mouse);
        }
        _ => {}
    }
}

pub fn run_tui(ctx: crate::sys::Ctx, opts: TuiOptions) -> Result<TuiOutcome> {
    let guard = TerminalGuard::enter().context("failed to initialize terminal")?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend).context("failed to create terminal")?;
    let mut app = App::new(ctx, opts);
    loop {
        app.tick = app.tick.wrapping_add(1);
        app.poll_runner();
        app.poll_overlays();
        app.poll_background();
        terminal
            .draw(|frame| draw(frame, &mut app))
            .context("terminal draw failed")?;
        if app.should_quit {
            break;
        }
        // Wait for the next event (short timeout so background refreshes and the
        // 1s telemetry sampler repaint quickly), then drain everything queued in
        // one burst so mouse motion and key repeats never build a lag backlog.
        if event::poll(Duration::from_millis(50)).context("terminal event poll failed")? {
            handle_event(
                &mut app,
                event::read().context("terminal event read failed")?,
            );
            while event::poll(Duration::ZERO).context("terminal event poll failed")? {
                handle_event(
                    &mut app,
                    event::read().context("terminal event read failed")?,
                );
                if app.should_quit {
                    break;
                }
            }
        }
    }
    let _ = terminal.show_cursor();
    drop(terminal);
    drop(guard);
    Ok(app.take_outcome())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_frame_renders_keyboard_first_layout() {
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
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("temper v"), "{text}");
        assert!(text.contains("MONITOR"), "{text}");
        assert!(text.contains("├─ ◉ Dashboard"), "{text}");
        assert!(text.contains("[i] About"), "{text}");
        assert!(text.contains("CPU ["), "{text}");
        // The dashboard is a single sidebar item: no sub-tab bar.
        assert!(!text.contains(" View "), "{text}");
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

    fn frame_text(app: &mut App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    fn content_part(row: &str) -> String {
        row.split("│ │").nth(1).unwrap_or(row).to_string()
    }

    fn char_pos(row: &str, needle: &str) -> usize {
        let byte = row.find(needle).unwrap();
        row[..byte].chars().count()
    }

    fn frame_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    #[test]
    fn users_logs_and_sync_render_cleanly() {
        let mut app = test_app();
        app.switch_section(app::Section::Users);
        app.users.accounts = vec![crate::users::UserAccount {
            name: "root".into(),
            uid: 0,
            gid: 0,
            gecos: "root".into(),
            home: "/root".into(),
            shell: "/bin/bash".into(),
            groups: vec!["root".into()],
            locked: false,
            sudo: crate::users::SudoPolicy::None,
            keys: Vec::new(),
            is_root: true,
            is_current: true,
            linger: false,
            sessions: Vec::new(),
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Accounts"), "{text}");
        assert!(text.contains("root"), "{text}");
        assert!(text.contains("Change password"), "{text}");
        assert!(text.contains("Linger"), "{text}");
        assert!(text.contains("Active sessions"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Logs);
        app.logs.sources = vec![crate::logs::LogSource {
            id: "ssh-auth".into(),
            title: "SSH & Auth".into(),
            category: crate::logs::LogCategory::Priority,
            target: crate::logs::LogTarget::Journal {
                units: Vec::new(),
                kernel: false,
            },
            failed: false,
            detail: String::new(),
        }];
        app.logs.lines = vec!["a very long log line without any ellipsis ".repeat(8)];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("SSH & Auth"), "{text}");
        assert!(text.contains("PRIORITY"), "{text}");
        assert!(text.contains("Live:"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Presets);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Import / Export"), "{text}");
        assert!(text.contains("Preset"), "{text}");
        assert!(text.contains("JSON"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }

    #[test]
    fn logs_and_users_walk_back_to_the_sidebar() {
        let mut app = test_app();
        app.switch_section(app::Section::Logs);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Left,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.nav_focus, app::NavFocus::Sidebar);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.nav_focus, app::NavFocus::Content);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.logs.focus, app::LogsFocus::Viewer);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.logs.focus, app::LogsFocus::Sources);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.nav_focus, app::NavFocus::Sidebar);

        app.switch_section(app::Section::Users);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Left,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.nav_focus, app::NavFocus::Sidebar);
    }
    #[test]
    fn sync_lives_under_config_and_owns_its_digit_keys() {
        let mut app = test_app();
        let rows = app.sidebar_rows();
        let config_at = rows
            .iter()
            .position(|(group, label, _)| *group && *label == "TEMPER")
            .expect("TEMPER group");
        let next_group = rows[config_at + 1..]
            .iter()
            .position(|(group, _, _)| *group)
            .map(|pos| config_at + 1 + pos)
            .unwrap_or(rows.len());
        assert!(rows[config_at + 1..next_group]
            .iter()
            .any(|(group, _, section)| !*group && *section == Some(app::Section::Presets)));
        assert_eq!(app::Section::Presets.group(), "TEMPER");

        app.switch_section(app::Section::Presets);
        assert_eq!(app.sync_view.format, app::SyncFormat::Json);
        for (key, expected) in [
            (crossterm::event::KeyCode::Char('2'), app::SyncFormat::Env),
            (crossterm::event::KeyCode::Char('3'), app::SyncFormat::B64),
            (crossterm::event::KeyCode::Char('1'), app::SyncFormat::Json),
        ] {
            app.handle_key(crossterm::event::KeyEvent::new(
                key,
                crossterm::event::KeyModifiers::NONE,
            ));
            assert_eq!(app.sync_view.format, expected);
            assert_eq!(app.section, app::Section::Presets);
        }
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('p'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(matches!(app.overlay, Some(app::Overlay::Input(_))));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('i'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.section, app::Section::About);
    }

    #[test]
    fn logs_search_editing_swallows_global_hotkeys() {
        let mut app = test_app();
        app.switch_section(app::Section::Logs);
        app.logs.focus = app::LogsFocus::Viewer;
        app.logs.search_editing = true;
        for c in ['q', 'i', '1', '?'] {
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(c),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        assert_eq!(app.logs.search.value(), "qi1?");
        assert!(!app.should_quit);
        assert_eq!(app.section, app::Section::Logs);
        app.handle_paste(" pasted");
        assert_eq!(app.logs.search.value(), "qi1? pasted");
    }

    #[test]
    fn picker_wraps_long_keys_and_user_details_follow_the_action() {
        let long = format!(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl {} tail-marker",
            "x".repeat(90)
        );
        let mut app = test_app();
        app.switch_section(app::Section::Users);
        let keys: Vec<crate::users::SshKey> = (0..20)
            .map(|i| crate::users::SshKey {
                raw: long.clone(),
                kind: "ssh-ed25519".into(),
                comment: format!("k{}", i),
                fingerprint: format!("SHA256:{}", i),
            })
            .collect();
        app.users.accounts = vec![crate::users::UserAccount {
            name: "deploy".into(),
            uid: 1000,
            gid: 1000,
            gecos: "Deploy".into(),
            home: "/home/deploy".into(),
            shell: "/bin/bash".into(),
            groups: vec!["sudo".into()],
            locked: false,
            sudo: crate::users::SudoPolicy::Password,
            keys,
            is_root: false,
            is_current: false,
            linger: false,
            sessions: Vec::new(),
        }];
        app.users.focus = app::UsersFocus::Details;
        app.users.action = 7;
        app.users.last_action = usize::MAX;
        app.overlay = Some(app::Overlay::Picker(app::PickerModal {
            title: "SSH keys".into(),
            user: "deploy".into(),
            items: vec![long.clone()],
            checked: Vec::new(),
            selected: 0,
            action: app::PickerAction::Keys,
        }));
        let text = frame_text(&mut app, 100, 20);
        assert!(text.contains("tail-marker"), "{text}");
        assert!(!text.contains('…'), "{text}");
        assert_eq!(
            app.hitmap.scroll_area_at(10, 7),
            Some(crate::tui::hitmap::ScrollArea::PickerList)
        );
        app.overlay = None;
        let _ = frame_text(&mut app, 100, 16);
        assert!(app.users.detail_scroll > 0, "action row auto-scrolled");
        assert_eq!(app.users.last_action, 7);
    }
    #[test]
    fn phase3a_views_render_cleanly() {
        let mut app = test_app();

        // Columnar Logs.
        app.switch_section(app::Section::Logs);
        app.logs.sources = vec![crate::logs::LogSource {
            id: "ssh-auth".into(),
            title: "SSH & Auth".into(),
            category: crate::logs::LogCategory::Priority,
            target: crate::logs::LogTarget::Journal {
                units: Vec::new(),
                kernel: false,
            },
            failed: false,
            detail: String::new(),
        }];
        let long = "a very long journal message ".repeat(8);
        app.logs.lines = vec![format!(
            r#"{{"__REALTIME_TIMESTAMP":"1700000000000000","PRIORITY":"3","_SYSTEMD_UNIT":"nginx.service","MESSAGE":"{}"}}"#,
            long
        )];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("PRIO"), "{text}");
        assert!(text.contains("nginx"), "{text}");
        assert!(text.contains("[Error ]"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Compose stacks.
        app.switch_section(app::Section::Containers);
        app.stacks.stacks = vec![crate::stacks::Stack {
            name: "web".into(),
            dir: "/opt/stacks/web".into(),
            compose_file: "/opt/stacks/web/compose.yaml".into(),
            runtime: "docker".into(),
            owner: "root".into(),
            status: "running".into(),
            services: vec!["web (running)".into()],
            env_exists: true,
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Stacks (1)"), "{text}");
        assert!(text.contains("web"), "{text}");
        assert!(text.contains("Up (start)"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Firewall USED column + unified Ports columns.
        let snapshot = crate::netinfo::NetworkSnapshot {
            firewall: vec![crate::firewall::Rule {
                num: 1,
                to: "8080/tcp".into(),
                action: "ALLOW IN".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            }],
            ports: vec![crate::netinfo::ListenPort {
                port: 8080,
                proto: "tcp".into(),
                bind: "0.0.0.0".into(),
                process: "nginx (42)".into(),
                pid: 42,
                container: "web".into(),
                firewall: "ALLOW".into(),
            }],
            firewall_status: "Status: active".into(),
            firewall_backend: "ufw".into(),
            ..Default::default()
        };
        app.switch_section(app::Section::Firewall);
        app.network.snapshot = Some(snapshot.clone());
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("USED"), "{text}");
        assert!(text.contains("ctr:web (8080)"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Ports);
        app.network.snapshot = Some(snapshot);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("CONTAINER"), "{text}");
        assert!(text.contains("FIREWALL"), "{text}");
        assert!(text.contains("web"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Categorized cleanup.
        let cand = |cat: crate::cleanup::Category| crate::cleanup::Candidate {
            category: cat,
            target: "/x".into(),
            size_bytes: 1024,
            detail: "detail".into(),
            recommendation: cat.recommendation(),
            selected: cat.recommendation().default_selected(),
            min_age_days: 0,
        };
        app.switch_section(app::Section::Storage);
        app.storage_sub = 3;
        app.tools.cleanup.plan = Some(crate::cleanup::CleanupPlan {
            candidates: vec![
                cand(crate::cleanup::Category::AptCache),
                cand(crate::cleanup::Category::BuildCache),
                cand(crate::cleanup::Category::Journal),
            ],
            skipped: Vec::new(),
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("System Junk"), "{text}");
        assert!(text.contains("Container Garbage"), "{text}");
        assert!(text.contains("Log Files"), "{text}");
        assert!(text.contains("Recommended"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }
    #[test]
    fn firewall_actions_are_modal_and_stacks_wheel_scrolls() {
        let mut app = test_app();
        app.switch_section(app::Section::Firewall);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            firewall: vec![crate::firewall::Rule {
                num: 1,
                to: "8080/tcp".into(),
                action: "ALLOW IN".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            }],
            firewall_status: "Status: active".into(),
            firewall_backend: "ufw".into(),
            ..Default::default()
        });
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('a'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => assert_eq!(modal.key, "fw-add-rule"),
            other => panic!("expected add-rule input, got {other:?}"),
        }
        app.overlay = None;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('d'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => assert!(matches!(
                modal.action,
                app::ConfirmAction::FirewallDeleteRule { .. }
            )),
            other => panic!("expected delete confirmation, got {other:?}"),
        }
        app.overlay = None;

        // Compose stacks: wheel over the details pane scrolls, then selecting
        // another stack clears the logs and resets the offset.
        app.switch_section(app::Section::Containers);
        app.stacks.stacks = vec![
            crate::stacks::Stack {
                name: "one".into(),
                dir: "/opt/one".into(),
                compose_file: "/opt/one/compose.yaml".into(),
                runtime: "docker".into(),
                owner: "root".into(),
                status: "running".into(),
                services: Vec::new(),
                env_exists: false,
            },
            crate::stacks::Stack {
                name: "two".into(),
                dir: "/opt/two".into(),
                compose_file: "/opt/two/compose.yaml".into(),
                runtime: "docker".into(),
                owner: "root".into(),
                status: "stopped".into(),
                services: Vec::new(),
                env_exists: false,
            },
        ];
        app.stacks.focus = app::StacksFocus::Details;
        app.stacks.logs = Some(
            (0..300)
                .map(|i| format!("log line {}", i))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let _ = frame_text(&mut app, 110, 30);
        assert!(
            app.scroll_max
                .get(&crate::tui::hitmap::ScrollArea::ToolsBody)
                .copied()
                .unwrap_or(0)
                > 0
        );
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::ScrollDown,
            column: 70,
            row: 15,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        assert!(app.stacks.detail_scroll > 0);
        app.handle_hit(crate::tui::hitmap::HitAction::StackRow(1));
        assert!(app.stacks.logs.is_none());
        assert_eq!(app.stacks.detail_scroll, 0);
    }

    #[test]
    fn log_priority_badges_align_and_plain_sources_are_compact() {
        let mut app = test_app();
        app.switch_section(app::Section::Logs);
        app.logs.sources = vec![crate::logs::LogSource {
            id: "journal".into(),
            title: "Journal".into(),
            category: crate::logs::LogCategory::System,
            target: crate::logs::LogTarget::Journal {
                units: Vec::new(),
                kernel: false,
            },
            failed: false,
            detail: String::new(),
        }];
        app.logs.lines = vec![
            r#"{"__REALTIME_TIMESTAMP":"1700000000000000","PRIORITY":"3","_SYSTEMD_UNIT":"nginx.service","MESSAGE":"err-msg"}"#.to_string(),
            r#"{"__REALTIME_TIMESTAMP":"1700000001000000","PRIORITY":"5","_SYSTEMD_UNIT":"cron.service","MESSAGE":"notice-msg"}"#.to_string(),
        ];
        let text = frame_text(&mut app, 110, 30);
        let width = 110usize;
        let rows: Vec<String> = text
            .chars()
            .collect::<Vec<_>>()
            .chunks(width)
            .map(|r| r.iter().collect())
            .collect();
        let err_row = rows
            .iter()
            .find(|r| r.contains("err-msg"))
            .expect("error row");
        let notice_row = rows
            .iter()
            .find(|r| r.contains("notice-msg"))
            .expect("notice row");
        let err_col = err_row[..err_row.find("err-msg").unwrap()].chars().count();
        let notice_col = notice_row[..notice_row.find("notice-msg").unwrap()]
            .chars()
            .count();
        assert_eq!(err_col, notice_col, "priority badges must align");
        assert!(err_row.contains("[Error ]"), "{err_row}");
        assert!(notice_row.contains("[Notice]"), "{notice_row}");
        assert!(err_row.contains("nginx"), "{err_row}");
        assert!(!err_row.contains("nginx.service"), "{err_row}");

        // Plain file output: no blank DATE/SERVICE column gap.
        app.logs.lines = vec!["plain file log message".to_string()];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("PRIO"), "{text}");
        assert!(!text.contains("DATE"), "{text}");
        let info_col = text.find("[Info").expect("priority badge");
        let msg_col = text.find("plain file log message").expect("plain message");
        assert!(
            msg_col - info_col < 12,
            "plain message should follow the badge directly"
        );
    }
    #[test]
    fn phase3b_views_and_service_wizard_render_cleanly() {
        let mut app = test_app();

        app.switch_section(app::Section::Diagnostics);
        app.diagnostics_sub = 1;
        app.triage.report = Some(crate::triage::TriageReport {
            cpu: crate::triage::CpuSample {
                user: 10.0,
                system: 5.0,
                iowait: 20.0,
                steal: 12.0,
                idle: 50.0,
            },
            cpu_level: Some(crate::triage::Level::Warn),
            cpu_notes: vec!["CPU steal 12%".into()],
            inodes: vec![crate::triage::InodeRow {
                mount: "/".into(),
                fs_type: "ext4".into(),
                used: 85,
                total: 100,
                pct: 85.0,
            }],
            oom: vec![crate::triage::OomEvent {
                timestamp: "2026-12-20".into(),
                victim: "1234 (nginx)".into(),
                message: "Out of memory: Killed process 1234 (nginx)".into(),
            }],
            tcp: std::collections::BTreeMap::from([("LISTEN".to_string(), 2)]),
            tcp_notes: vec!["SYN_RECV 30".into()],
            collected: "now".into(),
        });
        let text = frame_text(&mut app, 110, 30);
        for needle in [
            "CPU pressure",
            "Inode usage",
            "OOM killer history",
            "TCP socket states",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Audit);
        app.secaudit.report = Some(crate::secaudit::SecurityAuditReport {
            score: 84,
            max_score: 100,
            checks: vec![crate::secaudit::AuditCheck {
                id: "ssh-root".into(),
                category: "SSH".into(),
                title: "PermitRootLogin".into(),
                status: crate::secaudit::AuditStatus::Fail,
                weight: 20,
                detail: "PermitRootLogin is 'yes'".into(),
                fix: Some(crate::secaudit::FixAction::SetSysctl {
                    key: "net.ipv4.tcp_syncookies".into(),
                    value: "1".into(),
                }),
            }],
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Security Score"), "{text}");
        assert!(text.contains("[FAIL]"), "{text}");
        assert!(text.contains("fix:"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Certs);
        app.ssl_view.certs = vec![crate::ssl::CertInfo {
            subject_cn: "demo.example.com".into(),
            issuer_cn: "Demo CA".into(),
            sans: vec!["demo.example.com".into()],
            not_before: None,
            not_after: None,
            days_left: 12,
            urgency: crate::ssl::Urgency::Critical,
            source: "/etc/ssl/demo.pem".into(),
            verified: Some(true),
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("SSL / TLS Radar"), "{text}");
        assert!(text.contains("Days left"), "{text}");
        assert!(text.contains("demo.example.com"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Vpn);
        app.vpn.snapshot = Some(crate::vpn::VpnSnapshot {
            wg_installed: true,
            configs: Vec::new(),
            boot_enabled: std::collections::BTreeMap::new(),
            wg: vec![crate::vpn::WgInterface {
                name: "wg0".into(),
                public_key: "iface-public".into(),
                listen_port: 51820,
                peers: vec![
                    crate::vpn::WgPeer {
                        public_key: "peer-public".into(),
                        endpoint: "1.2.3.4:51820".into(),
                        allowed_ips: "10.0.0.2/32".into(),
                        latest_handshake: 1,
                        rx_bytes: 1024,
                        tx_bytes: 2048,
                        persistent_keepalive: "25".into(),
                        handshake: crate::vpn::Handshake::Online,
                        age: "12s ago".into(),
                    },
                    crate::vpn::WgPeer {
                        public_key: "peer-public-2".into(),
                        endpoint: "5.6.7.8:51820".into(),
                        allowed_ips: "10.0.0.3/32".into(),
                        latest_handshake: 1,
                        rx_bytes: 1,
                        tx_bytes: 2,
                        persistent_keepalive: "25".into(),
                        handshake: crate::vpn::Handshake::Online,
                        age: "3s ago".into(),
                    },
                ],
            }],
            tunnels: vec![crate::vpn::TunnelIface {
                name: "throne-tun".into(),
                operstate: "up".into(),
                mtu: 1420,
                ipv4: vec!["10.8.0.1/24".into()],
                ipv6: Vec::new(),
                rx_bytes: 10,
                tx_bytes: 20,
            }],
            services: vec![crate::vpn::VpnService {
                unit: "tailscaled.service".into(),
                active: "active".into(),
            }],
            collected: "now".into(),
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("WireGuard"), "{text}");
        app.set_active_sub(1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("peer-public"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.set_active_sub(2);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Tunnel interfaces"), "{text}");
        assert!(text.contains("VPN services"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Services);
        app.overlay = Some(app::Overlay::ServiceWizard(app::ServiceWizardModal {
            name: "demo".into(),
            exec_start: "/usr/bin/demo --flag".into(),
            ..Default::default()
        }));
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("New systemd Service"), "{text}");
        assert!(text.contains("[Unit]"), "{text}");
        assert!(text.contains("ExecStart=/usr/bin/demo --flag"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.overlay = None;

        for section in [
            app::Section::Diagnostics,
            app::Section::Audit,
            app::Section::Certs,
            app::Section::Vpn,
        ] {
            app.switch_section(section);
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Esc,
                crossterm::event::KeyModifiers::NONE,
            ));
            assert_eq!(app.nav_focus, app::NavFocus::Sidebar, "{:?}", section);
        }
    }
    #[test]
    fn service_wizard_navigation_paste_and_create_validation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Services);
        app.overlay = Some(app::Overlay::ServiceWizard(
            app::ServiceWizardModal::default(),
        ));
        let press = |app: &mut App, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        };
        press(&mut app, KeyCode::Down);
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => assert_eq!(m.selected, 1),
            other => panic!("wizard closed after Down: {other:?}"),
        }
        press(&mut app, KeyCode::Char(' '));
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => assert!(m.editing.is_some()),
            other => panic!("wizard closed after Space: {other:?}"),
        }
        app.handle_paste("hello world");
        press(&mut app, KeyCode::Enter);
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => {
                assert_eq!(m.description, "hello world");
                assert!(m.editing.is_none());
            }
            other => panic!("wizard closed after Enter: {other:?}"),
        }
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        app.handle_paste("/usr/bin/demo --flag");
        press(&mut app, KeyCode::Enter);
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => {
                assert_eq!(m.exec_start, "/usr/bin/demo --flag");
                assert_eq!(m.selected, 2);
            }
            other => panic!("wizard closed: {other:?}"),
        }
        // Clicking Restart cycles the enum and never opens a text cursor.
        app.handle_hit(crate::tui::hitmap::HitAction::WizardRow(5));
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => {
                assert!(m.editing.is_none());
                assert_eq!(m.restart, "always");
            }
            other => panic!("wizard closed after row click: {other:?}"),
        }
        // An invalid spec keeps the modal open with an error.
        app.handle_hit(crate::tui::hitmap::HitAction::WizardCreate);
        match &app.overlay {
            Some(app::Overlay::ServiceWizard(m)) => assert!(m.error.is_some()),
            other => panic!("wizard should stay open on validation error: {other:?}"),
        }
        press(&mut app, KeyCode::Esc);
        assert!(app.overlay.is_none());
    }
    #[test]
    fn dns_hosts_subtabs_scroll_and_restore() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = test_app();
        app.switch_section(app::Section::DnsHosts);
        assert_eq!(app.dns_sub, 0);
        let snapshot = crate::dns::DnsSnapshot {
            resolved_active: true,
            backend: "systemd-resolved (active)".into(),
            global_dns: vec!["1.1.1.1".into()],
            ..Default::default()
        };
        app.dns_hosts.snapshot = Some(snapshot.clone());
        app.dns_hosts.dns_servers = vec!["1.1.1.1".into()];
        app.dns_hosts.entries = (0..40)
            .map(|i| {
                (
                    i,
                    crate::quick::HostEntry {
                        ip: "10.0.0.5".into(),
                        names: vec![format!("host-{i}.internal")],
                    },
                )
            })
            .collect();
        // Both sub-tabs render cleanly with no ellipsis truncation.
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("DNS Servers"), "{text}");
        assert!(text.contains("unsaved") || !text.contains('…'), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.nav_focus = app::NavFocus::Content;
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.dns_sub, 1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("host-0.internal"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Wheel over the Hosts list moves the selection.
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 70,
            row: 15,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.dns_hosts.selected > 0);

        // Choosing a DNS preset loads values into the editable config.
        app.set_active_sub(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE));
        assert!(matches!(app.overlay, Some(app::Overlay::DnsPresets(_))));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        assert!(app.dns_hosts.resolved.dns.contains("cloudflare-dns.com"));

        // Last-page ids round-trip for every section.
        for section in app::Section::ALL {
            assert_eq!(app::Section::from_id(section.id()), Some(section));
        }

        // Saved page restores section, active sub-tab and sidebar collapse.
        let mut restored = test_app();
        restored.restore_ui_state(&crate::uistate::UiState {
            section: "dns_hosts".into(),
            sub: 1,
            sidebar_collapsed: true,
        });
        assert_eq!(restored.section, app::Section::DnsHosts);
        assert_eq!(restored.dns_sub, 1);
        assert!(restored.sidebar_collapsed);
        // Unknown ids and out-of-range sub-tabs fall back safely.
        let mut fallback = test_app();
        fallback.restore_ui_state(&crate::uistate::UiState {
            section: "does-not-exist".into(),
            sub: 99,
            sidebar_collapsed: false,
        });
        assert_eq!(fallback.section, app::Section::Dashboard);
        fallback.restore_ui_state(&crate::uistate::UiState {
            section: "dns_hosts".into(),
            sub: 99,
            sidebar_collapsed: false,
        });
        assert_eq!(fallback.dns_sub, 1);
    }

    #[test]
    fn dns_hosts_and_proxy_views_render_with_masked_secrets() {
        let mut app = test_app();
        app.switch_section(app::Section::DnsHosts);
        app.dns_hosts.dns_servers = vec!["1.1.1.1".into()];
        app.dns_hosts.entries = vec![(
            1,
            crate::quick::HostEntry {
                ip: "10.0.0.5".into(),
                names: vec!["db.internal".into()],
            },
        )];
        app.dns_hosts.snapshot = Some(crate::dns::DnsSnapshot {
            resolved_active: true,
            backend: "systemd-resolved (active)".into(),
            global_dns: vec!["1.1.1.1".into()],
            ..Default::default()
        });
        app.dns_hosts.resolved.dns = "1.1.1.1".into();
        app.dns_hosts.loaded.dns = "1.1.1.1".into();
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("DNS & Hosts"), "{text}");
        assert!(text.contains("1.1.1.1"), "{text}");
        assert!(text.contains("DNS Servers"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Tab switches to the Hosts sub-tab from the content pane.
        app.nav_focus = app::NavFocus::Content;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.dns_sub, 1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("db.internal"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.settings.proxy_url = "http://user:supersecret@10.0.0.1:8080".into();
        app.switch_section(app::Section::Proxy);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Proxy"), "{text}");
        assert!(!text.contains("supersecret"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }

    #[test]
    fn dns_fallback_shows_apply_action_and_unsaved_changes() {
        let mut app = test_app();
        app.switch_section(app::Section::DnsHosts);
        app.dns_hosts.snapshot = Some(crate::dns::DnsSnapshot {
            resolved_active: false,
            backend: "/etc/resolv.conf".into(),
            ..Default::default()
        });
        app.dns_hosts.resolv.nameservers = vec!["1.1.1.1".into()];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[a] Apply"), "{text}");
        assert!(!text.contains("Apply & Restart"), "{text}");
        assert!(text.contains("● unsaved changes"), "{text}");

        app.dns_hosts.loaded_resolv = app.dns_hosts.resolv.clone();
        let text = frame_text(&mut app, 110, 30);
        assert!(!text.contains("● unsaved changes"), "{text}");
    }

    #[test]
    fn fail2ban_and_containers_render_without_ellipsis() {
        let mut app = test_app();
        app.switch_section(app::Section::Fail2ban);
        app.fail2ban.snapshot = Some(crate::fail2ban::Fail2banSnapshot {
            installed: true,
            active: true,
            jails: vec![crate::fail2ban::JailStatus {
                name: "sshd".into(),
                currently_failed: 3,
                total_failed: 9,
                currently_banned: 1,
                total_banned: 4,
                banned_ips: vec!["203.0.113.9".into()],
            }],
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Jails (1)"), "{text}");
        assert!(text.contains("sshd"), "{text}");
        assert!(text.contains("203.0.113.9"), "{text}");
        assert!(text.contains("[b] Ban IP"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Auto-scroll keeps a far-down banned IP visible when selected.
        let mut many = Vec::new();
        for i in 0..40 {
            many.push(format!("198.51.100.{}", i + 1));
        }
        app.fail2ban.snapshot.as_mut().unwrap().jails[0].banned_ips = many;
        app.fail2ban.focus = app::Fail2banFocus::BannedIps;
        app.fail2ban.ip_selected = 39;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("198.51.100.40"), "{text}");
        let detail_scroll = app.fail2ban.detail_scroll;
        assert!(detail_scroll > 0);
        // Wheel scroll on the detail pane does not snap the selection back.
        app.fail2ban.ip_selected = 39;
        let _ = frame_text(&mut app, 110, 30);
        assert_eq!(app.fail2ban.detail_scroll, detail_scroll);

        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('b'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert!(modal.key.starts_with("fail2ban-ban:"));
            }
            other => panic!("ban modal not opened: {other:?}"),
        }
        app.overlay = None;

        app.switch_section(app::Section::Containers);
        app.containers.rows = vec![crate::containers::ContainerRow {
            runtime: "docker".into(),
            owner: "root".into(),
            id: "3f4a1b2c9d8e".into(),
            name: "web-nginx".into(),
            image: "nginx:1.27".into(),
            state: "running".into(),
            status: "Up 2 hours".into(),
            ports: "0.0.0.0:80->80/tcp".into(),
        }];
        app.containers.images_loaded = true;
        app.containers.images = vec![crate::containers::ImageRow {
            runtime: "docker".into(),
            owner: "root".into(),
            id: "sha256:aaaa1111bbbb".into(),
            repo: "nginx".into(),
            tag: "1.27".into(),
            size: "142MB".into(),
            created: "2 weeks ago".into(),
        }];
        app.containers.image_last_selected = None;
        for sub in 0..4 {
            app.set_active_sub(sub);
            if sub == 2 {
                let text = frame_text(&mut app, 110, 30);
                assert!(text.contains("nginx:1.27"), "{text}");
                assert!(text.contains("[P] Prune dangling"), "{text}");
            }
            if sub == 3 {
                app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
                    docker: crate::containers::ContainerRuntime {
                        name: "Docker".into(),
                        installed: true,
                        version: "Docker version 27.3.1".into(),
                        service: "active".into(),
                        settings: vec![("Log driver".into(), "json-file".into())],
                    },
                    podman: crate::containers::ContainerRuntime {
                        name: "Podman".into(),
                        ..Default::default()
                    },
                    rootless_users: Vec::new(),
                    compose: vec![("docker compose".into(), "2.29.7".into())],
                    network: vec![(
                        "Docker registry mirrors".into(),
                        "https://mirror.example.com".into(),
                    )],
                    disk: vec!["Images  12  4  1.2GB  800MB".into()],
                });
            }
            let text = frame_text(&mut app, 110, 30);
            assert!(!text.contains('…'), "sub {}: {}", sub, text);
        }
        app.set_active_sub(1);
        app.containers.message = Some("web-nginx: Stop ok".into());
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("web-nginx"), "{text}");
        assert!(text.contains("web-nginx: Stop ok"), "{text}");
        assert!(text.contains("[R] Restart"), "{text}");
        app.containers.message = None;
        // `s` on a running container asks before stopping it.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('s'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(matches!(
                    modal.action,
                    app::ConfirmAction::ContainerStop { .. }
                ));
            }
            other => panic!("stop confirmation not opened: {other:?}"),
        }
        app.overlay = None;

        // The active sub-tab round-trips through the persisted UI state.
        let mut restored = test_app();
        restored.restore_ui_state(&crate::uistate::UiState {
            section: "containers".into(),
            sub: 2,
            sidebar_collapsed: false,
        });
        assert_eq!(restored.section, app::Section::Containers);
        assert_eq!(restored.containers_sub, 2);
    }

    #[test]
    fn cron_and_ssh_views_render_cleanly() {
        let mut app = test_app();
        app.switch_section(app::Section::Cron);
        app.tools.cron.managed = vec![crate::cronjobs::ManagedCron {
            slug: "backup".into(),
            path: "/etc/cron.d/temper-backup".into(),
            schedule: "0 3 * * *".into(),
            user: "root".into(),
            command: "/usr/local/bin/backup".into(),
            enabled: true,
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("backup"), "{text}");
        assert!(text.contains("[a] New"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.set_active_sub(1);
        app.tools.cron.timers = vec![crate::cronjobs::TimerRow {
            unit: "logrotate.timer".into(),
            next: "Sun 2026-12-21 00:00:00 UTC".into(),
            left: "10h".into(),
            last: "Sun 2026-12-20 00:00:00 UTC".into(),
            passed: "13h ago".into(),
            activates: "logrotate.service".into(),
            active: true,
            enabled: true,
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("logrotate.timer"), "{text}");
        assert!(text.contains("[s] Start/Stop"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Ssh);
        let load = crate::sshcfg::SshConfigLoad {
            config: crate::sshcfg::SshConfig {
                port: "2222".into(),
                ..Default::default()
            },
            effective: true,
            penalty_supported: true,
            active: true,
            ssh_client: Some("203.0.113.4 50000 22".into()),
            guard_active: false,
            has_authorized_keys: true,
        };
        app.ssh_view.draft = load.config.clone();
        app.ssh_view.loaded = load.config.clone();
        app.ssh_view.load = Some(load);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[a] Apply Safely"), "{text}");
        assert!(text.contains("2222"), "{text}");
        assert!(!text.contains("● unsaved changes"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.ssh_view.draft.port = "2200".into();
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("● unsaved changes"), "{text}");
        app.set_active_sub(1);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            logins: vec![crate::logs::LoginEvent {
                accepted: true,
                user: "root".into(),
                source_ip: "203.0.113.4".into(),
                method: "publickey".into(),
                time: "Dec 20 12:00:00".into(),
            }],
            ssh_summary: vec![("Active logins".into(), "1".into())],
            ..Default::default()
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("SSH Logins (1)"), "{text}");
        assert!(text.contains("203.0.113.4"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }

    #[test]
    fn packages_and_kernel_render_without_ellipsis_on_all_subtabs() {
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.packages.updates_loaded = true;
        app.packages.updates = vec![
            crate::packages::UpdatePkg {
                name: "curl".into(),
                current: "8.5.0-1".into(),
                candidate: "8.5.0-2".into(),
                repo: "noble-updates".into(),
                security: false,
            },
            crate::packages::UpdatePkg {
                name: "openssl".into(),
                current: "3.0.2-1".into(),
                candidate: "3.0.2-2".into(),
                repo: "noble-security".into(),
                security: true,
            },
        ];
        app.packages.update_last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Updates (2)"), "{text}");
        assert!(text.contains("curl"), "{text}");
        assert!(text.contains("[SECURITY]"), "{text}");
        assert!(text.contains("[U] All"), "{text}");
        assert!(text.contains("[r] Ref"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.set_active_sub(1);
        app.packages.installed_loaded = true;
        app.packages.installed = vec![crate::packages::InstalledPkg {
            name: "nginx".into(),
            version: "1.24.0-1".into(),
            arch: "amd64".into(),
            summary: "small, powerful, scalable web/proxy server".into(),
            held: true,
        }];
        app.packages.installed_last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Installed (1)"), "{text}");
        assert!(text.contains("[HELD] nginx"), "{text}");
        assert!(text.contains("[h] Unhold"), "{text}");
        assert!(text.contains("[v] Info"), "{text}");
        assert!(text.contains("[s] Search"), "{text}");
        assert!(text.contains("[x] Del"), "{text}");
        assert!(text.contains("[r] Ref"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.set_active_sub(2);
        app.packages.repos_loaded = true;
        app.packages.repos = vec![crate::packages::RepoEntry {
            source: "/etc/apt/sources.list".into(),
            kind: "deb".into(),
            name: "deb.debian.org/noble".into(),
            detail: "https://deb.debian.org/debian".into(),
            enabled: true,
            raw: "deb https://deb.debian.org/debian noble main contrib".into(),
        }];
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Repositories (1)"), "{text}");
        assert!(text.contains("enabled"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Kernel);
        app.kernel.sysctl_loaded = true;
        app.kernel.sysctl = vec![
            crate::kernel::SysctlRow {
                key: "net.ipv4.tcp_congestion_control".into(),
                value: "bbr".into(),
                persisted: "bbr".into(),
                ..Default::default()
            },
            crate::kernel::SysctlRow {
                key: "vm.swappiness".into(),
                value: "60".into(),
                persisted: "10".into(),
                ..Default::default()
            },
        ];
        app.kernel.sysctl_last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Sysctl (2)"), "{text}");
        assert!(text.contains("net.ipv4.tcp_congestion_control"), "{text}");
        assert!(text.contains("PERSISTED"), "{text}");
        assert!(text.contains("10"), "{text}");
        assert!(text.contains("[Enter] Edit"), "{text}");
        assert!(text.contains("[P] Presets"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.set_active_sub(1);
        app.kernel.modules_loaded = true;
        app.kernel.modules = vec![crate::kernel::ModuleRow {
            name: "overlay".into(),
            size: 212992,
            used_by: "-".into(),
        }];
        app.kernel.modules_last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Modules (1)"), "{text}");
        assert!(text.contains("overlay"), "{text}");
        assert!(text.contains("[l] Load module"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.set_active_sub(2);
        app.kernel.limits_loaded = true;
        app.kernel.limits = Some(crate::kernel::LimitsSnapshot {
            tuned: "virtual-guest".into(),
            bbr_active: true,
            osrelease: "6.6.0-test".into(),
            cmdline: "BOOT_IMAGE=/vmlinuz".into(),
            limits: vec![(
                "* soft nofile".into(),
                "65535  (/etc/security/limits.conf)".into(),
            )],
            ..Default::default()
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Tuned & Limits"), "{text}");
        assert!(text.contains("Kernel release"), "{text}");
        assert!(text.contains("virtual-guest"), "{text}");
        assert!(text.contains("* soft nofile"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }

    #[test]
    fn packages_installed_filter_swallows_global_keys_and_esc_clears() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(1);
        app.packages.filter_editing = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(!app.should_quit);
        assert_eq!(app.packages.filter.value(), "q");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.packages.filter.value().is_empty());
        assert!(!app.packages.filter_editing);
        // A second Esc (with the filter empty) walks back to the sidebar.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.nav_focus, app::NavFocus::Sidebar);
    }

    #[test]
    fn packages_install_key_a_opens_modal_not_about() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.packages.updates_loaded = true;
        app.packages.updates = vec![crate::packages::UpdatePkg {
            name: "curl".into(),
            current: "1".into(),
            candidate: "2".into(),
            repo: "updates".into(),
            security: false,
        }];
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(app.section, app::Section::Packages);
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => assert_eq!(modal.key, "pkg-install"),
            other => panic!("expected pkg-install input modal, got {other:?}"),
        }
        // The Installed tab uses the same `a` binding.
        app.overlay = None;
        app.set_active_sub(1);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => assert_eq!(modal.key, "pkg-install"),
            other => panic!("expected pkg-install input modal, got {other:?}"),
        }
        app.overlay = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[a] Add"), "{text}");
        assert!(text.contains("[/] Filter"), "{text}");
    }

    #[test]
    fn storage_services_and_host_views_render_cleanly() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();

        // Storage: Disks, Mounts and Swap tabs render with zero ellipsis.
        app.switch_section(app::Section::Storage);
        app.storage.loaded = true;
        app.storage.snapshot = Some(crate::storage::StorageSnapshot {
            disks: crate::storage::StorageDisks {
                devices: vec![crate::storage::BlockDevice {
                    name: "sda".into(),
                    size: 256_060_514_304,
                    dev_type: "disk".into(),
                    fstype: String::new(),
                    mountpoint: String::new(),
                    model: "Samsung SSD 980 PRO".into(),
                    smart: "PASSED".into(),
                }],
                usage: vec![("/var".into(), "2.0 GiB".into())],
                raid: vec![crate::storage::RaidArray {
                    device: "md0".into(),
                    level: "raid1".into(),
                    state: "active".into(),
                    detail: "sda1[0] sdb1[1]  [UU]".into(),
                }],
                lvm: vec![crate::storage::LvmVolume {
                    vg: "vg0".into(),
                    lv: "root".into(),
                    size: "20.00g".into(),
                    attr: "-wi-ao----".into(),
                }],
            },
            mounts: vec![
                crate::storage::MountRow {
                    source: "/dev/sda2".into(),
                    target: "/".into(),
                    fstype: "ext4".into(),
                    options: "rw,relatime".into(),
                    mounted: true,
                    in_fstab: true,
                },
                crate::storage::MountRow {
                    source: "UUID=ghi".into(),
                    target: "/backup".into(),
                    fstype: "xfs".into(),
                    options: "defaults".into(),
                    mounted: false,
                    in_fstab: true,
                },
            ],
            swaps: vec![crate::storage::SwapRow {
                filename: "/swapfile".into(),
                kind: "file".into(),
                size_kb: 2_097_148,
                used_kb: 0,
                priority: -2,
                active: true,
            }],
            ..Default::default()
        });
        app.storage.mounts_last_selected = None;
        app.storage.swap_last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Storage — Disks"), "{text}");
        assert!(text.contains("Samsung SSD 980 PRO"), "{text}");
        assert!(text.contains("PASSED"), "{text}");
        assert!(text.contains("Software RAID"), "{text}");
        assert!(text.contains("md0"), "{text}");
        assert!(text.contains("LVM"), "{text}");
        assert!(text.contains("vg0/root"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.set_active_sub(1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Storage — Mounts (2)"), "{text}");
        assert!(text.contains("/backup"), "{text}");
        assert!(text.contains("[m] Mount/Umount"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.set_active_sub(2);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Storage — Swap (1)"), "{text}");
        assert!(text.contains("/swapfile"), "{text}");
        assert!(text.contains("[a] New swapfile"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Services: filter, state cycle, override modal, and logs jump.
        app.switch_section(app::Section::Services);
        app.services.rows = vec![
            crate::services::ServiceRow {
                unit: "ssh.service".into(),
                load: "loaded".into(),
                active: "active".into(),
                sub: "running".into(),
                description: "OpenSSH".into(),
                enabled: "enabled".into(),
            },
            crate::services::ServiceRow {
                unit: "cron.service".into(),
                load: "loaded".into(),
                active: "failed".into(),
                sub: "failed".into(),
                description: "Cron".into(),
                enabled: "enabled".into(),
            },
        ];
        app.services.last_selected = None;
        let text = frame_text(&mut app, 170, 30);
        assert!(text.contains("Services (2) — state: All"), "{text}");
        assert!(text.contains("ssh.service"), "{text}");
        assert!(text.contains("[/] Filter"), "{text}");
        assert!(text.contains("[o] Override"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(
            app.services.state_filter,
            crate::services::ServiceStateFilter::Active
        );
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Services (1) — state: Active"), "{text}");
        app.services.state_filter = crate::services::ServiceStateFilter::All;
        app.services.selected = app
            .visible_services()
            .iter()
            .position(|r| r.unit == "ssh.service")
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert_eq!(modal.key, "service-override:ssh.service");
                assert!(modal.multiline);
                assert!(modal.input.value().starts_with("[Service]"));
            }
            other => panic!("expected service override modal, got {other:?}"),
        }
        app.overlay = None;
        // `v` loads the unit file on a worker thread.
        app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert!(app.services.unit_view_rx.is_some());
        app.services.unit_view_rx = None;
        // Masking a critical unit asks first.
        app.services.selected = app
            .visible_services()
            .iter()
            .position(|r| r.unit == "ssh.service")
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(modal.title.contains("mask"), "{:?}", modal.title);
            }
            other => panic!("expected critical mask confirmation, got {other:?}"),
        }
        app.overlay = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.section, app::Section::Logs);
        assert_eq!(app.logs.focus, app::LogsFocus::Viewer);
        assert!(app
            .logs
            .sources
            .get(app.logs.source_idx)
            .map(|s| s.id == "unit:ssh.service")
            .unwrap_or(false));

        // Diagnostics > Hardware surfaces sysfs temperatures.
        app.switch_section(app::Section::Diagnostics);
        app.set_active_sub(2);
        app.tools.vps.info = Some(crate::vpsinfo::VpsInfo {
            temps: vec![("coretemp (Core 0)".into(), 45.0), ("nvme".into(), 38.5)],
            ..Default::default()
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Temp coretemp (Core 0)"), "{text}");
        assert!(text.contains("45.0 °C"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // State > Config exposes the safe /etc backup action.
        app.switch_section(app::Section::State);
        app.set_active_sub(0);
        app.config_view.content = "[proxy]\nurl = \"x\"\n".into();
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[b] Backup /etc"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Host: locale field, action bar, and guarded power confirmations.
        app.switch_section(app::Section::Host);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Locale"), "{text}");
        assert!(text.contains("[s] Sync clock"), "{text}");
        assert!(text.contains("[R] Reboot"), "{text}");
        assert!(text.contains("[P] Poweroff"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.action, app::ConfirmAction::HostReboot)
            }
            other => panic!("expected reboot confirm, got {other:?}"),
        }
        app.overlay = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.action, app::ConfirmAction::HostPoweroff)
            }
            other => panic!("expected poweroff confirm, got {other:?}"),
        }
        app.overlay = None;
    }

    #[test]
    fn tab_cycles_storage_and_diagnostics_subtabs() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Storage);
        for expected in [1usize, 2, 3, 0] {
            app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert_eq!(app.storage_sub, expected);
        }
        app.switch_section(app::Section::Diagnostics);
        for expected in [1usize, 2, 0] {
            app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert_eq!(app.diagnostics_sub, expected);
        }
    }

    #[test]
    fn interfaces_vpn_and_certbot_views_render_cleanly() {
        let mut app = test_app();
        app.switch_section(app::Section::Interfaces);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            interfaces: vec![crate::netinfo::Iface {
                name: "eth0".into(),
                up: true,
                ipv4: vec!["192.168.1.5".into()],
                ipv6: vec!["fe80::1".into()],
                mac: "aa:bb:cc:dd:ee:ff".into(),
                mtu: 1500,
                rx_bytes: 1024,
                tx_bytes: 2048,
            }],
            ..Default::default()
        });
        for sub in 0..3 {
            app.set_active_sub(sub);
            if sub == 1 {
                app.network.routes = vec![crate::netcfg::RouteRow {
                    dest: "default".into(),
                    via: "192.168.1.1".into(),
                    dev: "eth0".into(),
                    proto: "dhcp".into(),
                    metric: "100".into(),
                    raw: "default via 192.168.1.1 dev eth0 proto dhcp metric 100".into(),
                }];
            }
            if sub == 2 {
                app.network.arp = vec![crate::netcfg::ArpRow {
                    ip: "192.168.1.1".into(),
                    dev: "eth0".into(),
                    lladdr: "aa:bb:cc:dd:ee:ff".into(),
                    state: "REACHABLE".into(),
                }];
            }
            let text = frame_text(&mut app, 110, 30);
            assert!(!text.contains('…'), "sub {}: {}", sub, text);
        }
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[f] Flush stale"), "{text}");

        // Regression: Interfaces tab 0 shows its action bar even with no message
        // (the message row must never overwrite it).
        app.network.message = None;
        app.set_active_sub(0);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("[s] Up/Down"), "{text}");
        assert!(text.contains("[a] Add IP"), "{text}");

        app.switch_section(app::Section::Vpn);
        app.vpn.snapshot = Some(crate::vpn::VpnSnapshot {
            wg_installed: true,
            configs: Vec::new(),
            boot_enabled: std::collections::BTreeMap::new(),
            wg: vec![crate::vpn::WgInterface {
                name: "wg0".into(),
                public_key: "iface-public".into(),
                listen_port: 51820,
                peers: vec![crate::vpn::WgPeer {
                    public_key: "peer-public-key".into(),
                    endpoint: "1.2.3.4:51820".into(),
                    allowed_ips: "10.0.0.2/32".into(),
                    latest_handshake: 1,
                    rx_bytes: 1024,
                    tx_bytes: 2048,
                    persistent_keepalive: "25".into(),
                    handshake: crate::vpn::Handshake::Online,
                    age: "12s ago".into(),
                }],
            }],
            ..Default::default()
        });
        app.vpn.last_selected = None;
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("VPN / WireGuard"), "{text}");
        assert!(text.contains("INTERFACE"), "{text}");
        app.set_active_sub(1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("peer-public-key"), "{text}");
        assert!(text.contains("[a] Add peer"), "{text}");
        assert!(text.contains("[g] Gen key"), "{text}");
        assert!(!text.contains('…'), "{text}");
        app.set_active_sub(2);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("Tunnel interfaces"), "{text}");
        assert!(text.contains("VPN services"), "{text}");
        assert!(!text.contains('…'), "{text}");

        app.switch_section(app::Section::Certs);
        app.ssl_view.certbot = Some(crate::ssl::CertbotStatus {
            installed: true,
            timer_active: true,
        });
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("certbot: installed"), "{text}");
        assert!(text.contains("timer: active"), "{text}");
        assert!(text.contains("[n] Issue"), "{text}");
        assert!(text.contains("[R] Renew"), "{text}");
        assert!(!text.contains('…'), "{text}");
    }

    #[test]
    fn ports_columns_align_and_firewall_policy_opens_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Ports);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            ports: vec![
                crate::netinfo::ListenPort {
                    port: 443,
                    proto: "tcp".into(),
                    bind: "0.0.0.0".into(),
                    process: "nginx (42)".into(),
                    pid: 42,
                    container: "web".into(),
                    firewall: "ALLOW".into(),
                },
                crate::netinfo::ListenPort {
                    port: 22,
                    proto: "tcp".into(),
                    bind: "127.0.0.1".into(),
                    process: "sshd (812)".into(),
                    pid: 812,
                    container: String::new(),
                    firewall: "ALLOW".into(),
                },
            ],
            ..Default::default()
        });
        let rows = frame_lines(&mut app, 130, 30);
        let header = rows
            .iter()
            .find(|r| r.contains("PROCESS (PID)"))
            .expect("ports header")
            .clone();
        let data = rows
            .iter()
            .find(|r| r.contains("nginx (42)"))
            .expect("ports row")
            .clone();
        // Compare display-column positions of the content pane (char counts,
        // so the wide ▲ indicator and sidebar glyphs do not skew byte offsets).
        let content = |row: &str| row.split("│ │").nth(1).unwrap_or(row).to_string();
        let char_pos = |row: &str, needle: &str| -> usize {
            let byte = row.find(needle).unwrap();
            row[..byte].chars().count()
        };
        let header_content = content(&header);
        let data_content = content(&data);
        for token in ["PROTO", "BIND", "PROCESS (PID)", "CONTAINER", "FIREWALL"] {
            let value = match token {
                "PROTO" => "tcp",
                "BIND" => "0.0.0.0",
                "PROCESS (PID)" => "nginx (42)",
                "CONTAINER" => "web",
                _ => "ALLOW",
            };
            let h = char_pos(&header_content, token);
            let d = char_pos(&data_content, value);
            assert_eq!(
                d, h,
                "column {} misaligned\n{}\n{}",
                token, header_content, data_content
            );
        }
        let text = frame_text(&mut app, 130, 30);
        assert!(text.contains("[r] Refresh"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Firewall `D` opens the policy picker, defaulting to deny.
        app.switch_section(app::Section::Firewall);
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "fw-policy");
                assert_eq!(modal.selected, 0);
            }
            other => panic!("expected fw-policy choice, got {other:?}"),
        }
        app.overlay = None;
    }

    #[test]
    fn firewall_has_one_header_line_and_columns_align_with_two_space_gaps() {
        let mut app = test_app();
        app.switch_section(app::Section::Firewall);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            firewall: vec![
                crate::firewall::Rule {
                    num: 1,
                    to: "80/tcp".into(),
                    action: "ALLOW IN".into(),
                    from: "Anywhere".into(),
                    kind: crate::firewall::RuleKind::Ufw,
                },
                crate::firewall::Rule {
                    num: 2,
                    to: "22/tcp".into(),
                    action: "ALLOW IN".into(),
                    from: "10.0.0.0/8".into(),
                    kind: crate::firewall::RuleKind::Ufw,
                },
            ],
            firewall_status: "Status: active".into(),
            firewall_backend: "ufw".into(),
            ..Default::default()
        });
        app.network.fw_sort_col = 0;
        app.network.fw_sort_dir = crate::tui::hitmap::SortDir::Asc;
        app.network.last_selected = usize::MAX;
        let rows = frame_lines(&mut app, 130, 30);
        let header_count = rows
            .iter()
            .filter(|r| {
                r.contains("ACTION") && r.contains("TO") && r.contains("FROM") && r.contains("USED")
            })
            .count();
        assert_eq!(header_count, 1, "duplicate firewall column header");
        let header = rows
            .iter()
            .find(|r| r.contains("ACTION") && r.contains("USED"))
            .unwrap();
        let data = rows
            .iter()
            .find(|r| r.contains("80/tcp") && r.contains("ALLOW IN"))
            .unwrap();
        let hc = content_part(header);
        let dc = content_part(data);
        assert_eq!(char_pos(&dc, "ALLOW IN"), char_pos(&hc, "ACTION"));
        assert_eq!(char_pos(&dc, "80/tcp"), char_pos(&hc, "TO"));
        assert_eq!(char_pos(&dc, "Anywhere"), char_pos(&hc, "FROM"));
        // Two-space gap between the num and action columns.
        let num_end = char_pos(&hc, "ACTION");
        assert!(num_end >= 3);
    }

    #[test]
    fn processes_removed_from_sidebar_and_uistate() {
        assert_eq!(app::Section::from_id("processes"), None);
        let mut restored = test_app();
        restored.restore_ui_state(&crate::uistate::UiState {
            section: "processes".into(),
            sub: 0,
            sidebar_collapsed: false,
        });
        assert_eq!(restored.section, app::Section::Dashboard);
        let monitor = crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "MONITOR")
            .unwrap()
            .1;
        assert_eq!(monitor.len(), 3);
        assert!(monitor.contains(&app::Section::Dashboard));
        assert!(monitor.contains(&app::Section::Diagnostics));
        assert!(monitor.contains(&app::Section::Logs));
    }

    #[test]
    fn connections_defaults_to_total_desc_and_shows_ban_bar() {
        let mut app = test_app();
        assert_eq!(app.network.remote_sort_col, 1);
        app.switch_section(app::Section::Ports);
        app.set_active_sub(1);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            remotes: vec![crate::netinfo::RemoteActivity {
                ip: "10.0.0.1".into(),
                total: 2,
                ..Default::default()
            }],
            ..Default::default()
        });
        app.network.last_selected = usize::MAX;
        let text = frame_text(&mut app, 130, 30);
        assert!(text.contains("TOTAL ▼"), "{text}");
        assert!(text.contains("[b] Ban"), "{text}");
        assert!(text.contains("[o] Sort"), "{text}");
        assert!(text.contains("[O] Dir"), "{text}");
        assert!(text.contains("[r] Refresh"), "{text}");
    }

    #[test]
    fn tab_cycles_ports_and_non_stacks_container_subtabs() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Ports);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.ports_sub, 1);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.ports_sub, 0);

        app.switch_section(app::Section::Containers);
        app.set_active_sub(1);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.containers_sub, 2);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.containers_sub, 3);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.containers_sub, 0);
        // On Stacks, Tab stays with the two-pane focus switch.
        app.stacks.stacks = vec![crate::stacks::Stack {
            name: "web".into(),
            dir: "/opt/stacks/web".into(),
            compose_file: "/opt/stacks/web/compose.yaml".into(),
            runtime: "docker".into(),
            owner: "root".into(),
            status: "running".into(),
            services: Vec::new(),
            env_exists: false,
        }];
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.containers_sub, 0);
        assert_eq!(app.stacks.focus, app::StacksFocus::Details);
    }

    #[test]
    fn sort_column_clicks_reorder_services_ports_firewall_and_audit() {
        let mut app = test_app();

        app.switch_section(app::Section::Services);
        app.services.rows = vec![
            crate::services::ServiceRow {
                unit: "cron.service".into(),
                active: "failed".into(),
                sub: "failed".into(),
                enabled: "enabled".into(),
                ..Default::default()
            },
            crate::services::ServiceRow {
                unit: "ssh.service".into(),
                active: "active".into(),
                sub: "running".into(),
                enabled: "enabled".into(),
                ..Default::default()
            },
        ];
        app.services.sort_col = 0;
        app.services.sort_dir = crate::tui::hitmap::SortDir::Asc;
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(0));
        assert_eq!(app.visible_services()[0].unit, "ssh.service");
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("UNIT ▼"), "{text}");

        app.switch_section(app::Section::Ports);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            ports: vec![
                crate::netinfo::ListenPort {
                    port: 22,
                    proto: "tcp".into(),
                    ..Default::default()
                },
                crate::netinfo::ListenPort {
                    port: 443,
                    proto: "tcp".into(),
                    ..Default::default()
                },
            ],
            remotes: vec![
                crate::netinfo::RemoteActivity {
                    ip: "10.0.0.1".into(),
                    total: 1,
                    ..Default::default()
                },
                crate::netinfo::RemoteActivity {
                    ip: "10.0.0.2".into(),
                    total: 9,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        app.set_active_sub(0);
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(0));
        assert_eq!(app.sorted_ports()[0].port, 443);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("PORT ▼"), "{text}");
        app.set_active_sub(1);
        app.network.remote_sort_col = 1;
        app.network.remote_sort_dir = crate::tui::hitmap::SortDir::Desc;
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(1));
        assert_eq!(app.sorted_remotes()[0].total, 1);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("TOTAL ▲"), "{text}");

        app.switch_section(app::Section::Firewall);
        app.network.snapshot.as_mut().unwrap().firewall = vec![
            crate::firewall::Rule {
                num: 1,
                to: "80/tcp".into(),
                action: "ALLOW IN".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            },
            crate::firewall::Rule {
                num: 2,
                to: "443/tcp".into(),
                action: "ALLOW IN".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            },
        ];
        app.network.fw_sort_col = 0;
        app.network.fw_sort_dir = crate::tui::hitmap::SortDir::Asc;
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(0));
        assert_eq!(app.sorted_firewall_rules()[0].num, 2);
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("# ▼"), "{text}");

        // Removed Files section: unknown ids fall back to the Dashboard.
        assert_eq!(app::Section::from_id("files"), None);
        let mut fallback = test_app();
        fallback.restore_ui_state(&crate::uistate::UiState {
            section: "files".into(),
            sub: 0,
            sidebar_collapsed: false,
        });
        assert_eq!(fallback.section, app::Section::Dashboard);

        app.switch_section(app::Section::State);
        app.set_active_sub(2);
        app.tools.audit.records = vec![
            crate::audit::AuditRecord {
                timestamp: "2026-01-01 10:00:00".into(),
                status: "Success".into(),
                category: "files".into(),
                action: "write".into(),
                target: "a".into(),
                detail: "old".into(),
            },
            crate::audit::AuditRecord {
                timestamp: "2026-01-02 10:00:00".into(),
                status: "Failed".into(),
                category: "kernel".into(),
                action: "sysctl".into(),
                target: "b".into(),
                detail: "new".into(),
            },
        ];
        app.tools.audit.sort_col = 0;
        app.tools.audit.sort_dir = crate::tui::hitmap::SortDir::Desc;
        assert_eq!(
            app.sorted_audit_records()[0].timestamp,
            "2026-01-02 10:00:00"
        );
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(0));
        assert_eq!(
            app.sorted_audit_records()[0].timestamp,
            "2026-01-01 10:00:00"
        );
        let text = frame_text(&mut app, 110, 30);
        assert!(text.contains("TIME ▲"), "{text}");
    }

    #[test]
    fn noop_confirm_pins_close_hint_and_clamps_scroll() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.overlay = Some(app::Overlay::Confirm(app::ConfirmModal {
            title: "Process PID 1234".into(),
            lines: (0..120)
                .map(|i| format!("line {} of a long read-only output", i))
                .collect(),
            action: app::ConfirmAction::Noop,
            scroll: 0,
        }));
        let rows = frame_lines(&mut app, 100, 20);
        let hint_idx = rows
            .iter()
            .position(|r| r.contains("[Esc] Close"))
            .expect("pinned [Esc] Close hint");
        // The hint sits inside the bordered modal, above its bottom border.
        assert!(
            rows.iter().skip(hint_idx + 1).any(|r| r.contains('┘')),
            "{:?}",
            rows
        );
        let max = app
            .scroll_max
            .get(&crate::tui::hitmap::ScrollArea::Modal)
            .copied()
            .unwrap_or(0);
        assert!(max > 0);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => assert_eq!(modal.scroll, 1),
            other => panic!("modal closed after Down: {other:?}"),
        }
        for _ in 0..200 {
            app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        }
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => assert_eq!(modal.scroll, max),
            other => panic!("modal closed after PageDown: {other:?}"),
        }
        app.status = None;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        assert!(
            app.status.is_none(),
            "Esc must close silently: {:?}",
            app.status
        );
    }

    #[test]
    fn renamed_sections_keep_stable_ids() {
        for (id, section) in [
            ("presets", app::Section::Presets),
            ("cron", app::Section::Cron),
            ("host", app::Section::Host),
        ] {
            assert_eq!(app::Section::from_id(id), Some(section), "{}", id);
            assert_eq!(section.id(), id, "{:?}", section);
        }
        assert_eq!(app::Section::Presets.title(), "Import/Exp");
        assert_eq!(app::Section::Cron.title(), "Schedules");
        assert_eq!(app::Section::Host.title(), "Host & Time");
        assert!(crate::tui::widgets::display_width(app::Section::Host.title()) <= 11);
    }

    #[test]
    fn interfaces_blocks_use_semantic_colors_and_separators() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = test_app();
        app.switch_section(app::Section::Interfaces);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            interfaces: vec![
                crate::netinfo::Iface {
                    name: "eth0".into(),
                    up: true,
                    ipv4: vec!["192.168.1.5".into()],
                    ipv6: vec!["fe80::1".into()],
                    mac: "aa:bb:cc:dd:ee:ff".into(),
                    mtu: 1500,
                    rx_bytes: 2048,
                    tx_bytes: 4096,
                },
                crate::netinfo::Iface {
                    name: "eth1".into(),
                    up: false,
                    ipv4: vec!["10.0.0.9".into()],
                    ipv6: Vec::new(),
                    mac: "11:22:33:44:55:66".into(),
                    mtu: 1400,
                    rx_bytes: 1,
                    tx_bytes: 2,
                },
            ],
            ..Default::default()
        });
        app.network.iface_last_selected = None;
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(!text.contains('…'), "{text}");
        let char_index = |hay: &str, needle: &str| -> usize {
            let byte = hay.find(needle).unwrap();
            hay[..byte].chars().count()
        };
        let base_byte = text.find("eth0").expect("eth0 rendered");
        let base = text[..base_byte].chars().count();
        let up = base + char_index(&text[base_byte..], "UP");
        assert_eq!(buffer.content()[up].fg, crate::tui::theme::OK);
        let ipv4 = char_index(&text, "192.168.1.5");
        assert_eq!(
            buffer.content()[ipv4].fg,
            crate::tui::theme::ipv4().fg.unwrap()
        );
        let mac = char_index(&text, "aa:bb:cc:dd:ee:ff");
        assert_eq!(buffer.content()[mac].fg, crate::tui::theme::WARN);
        let down = char_index(&text, "↓");
        assert_eq!(buffer.content()[down].fg, crate::tui::theme::OK);
        let up_rate = char_index(&text, "↑");
        assert_eq!(buffer.content()[up_rate].fg, crate::tui::theme::ACCENT);
        // Interface blocks are separated by a blank line.
        let first = text.find("eth0").unwrap();
        let second = text.find("eth1").unwrap();
        assert!(second > first);
        let rows = frame_lines(&mut app, 120, 30);
        let row_of = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap();
        assert!(row_of("eth1") >= row_of("eth0") + 5);
    }

    #[test]
    fn revert_action_bar_sits_inside_the_border_without_space_toggle() {
        let mut app = test_app();
        app.switch_section(app::Section::Revert);
        let rows = frame_lines(&mut app, 110, 30);
        let bar = rows
            .iter()
            .find(|row| row.contains("[r] Revert"))
            .unwrap_or_else(|| panic!("no revert action bar in {:?}", rows));
        assert!(bar.contains("[u] Uninstall"), "{bar}");
        assert!(bar.contains("[p] Purge packages"), "{bar}");
        assert!(!bar.contains("[Space] Toggle"), "{bar}");
        assert!(bar.starts_with('│'), "action bar outside the frame: {bar}");
        assert!(bar.ends_with('│'), "action bar outside the frame: {bar}");
    }

    #[test]
    fn dashboard_shows_server_status_card_and_loading_line() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        app.switch_section(app::Section::Dashboard);
        app.system_state.dashboard = None;
        let (_tx, rx) = std::sync::mpsc::channel();
        app.system_state.dashboard_rx = Some(rx);
        app.tick = 20;
        let loading = frame_text(&mut app, 120, 30);
        assert!(
            loading.contains("Collecting system information"),
            "{loading}"
        );
        assert!(loading.contains(app.glyphs.spinner(app.tick)), "{loading}");

        app.system_state.dashboard_rx = None;
        app.system_state.dashboard = Some(crate::tui::views::system::SystemDashboard {
            os: "Ubuntu 24.04".into(),
            family: "debian".into(),
            pkg_mgr: "apt".into(),
            kernel: "6.8.0".into(),
            arch: "x86_64".into(),
            cpu: "Test CPU".into(),
            cores: 4,
            virt: "kvm".into(),
            hostname: "srv".into(),
            uptime: "1h 0m".into(),
            load: "0.1 / 0.1 / 0.1".into(),
            timezone: "UTC".into(),
            ntp: "synchronized".into(),
            swap_detail: "none".into(),
            primary_ip: "192.0.2.10".into(),
            firewall_active: true,
            firewall_backend: "ufw".into(),
            firewall_rules_count: 3,
            ssh_port: "22".into(),
            ssh_password_auth: "no".into(),
            ssh_root_login: "no".into(),
            fail2ban_state: "active".into(),
            mac_kind: crate::mac::MacKind::SeLinux,
            mac_state: "Enforcing (targeted)".into(),
            mac_enforcing: true,
            failed_units: 0,
            reboot_required: false,
        });
        app.system_state.dashboard_rx = None;
        let backend = TestBackend::new(140, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Server Status"), "{text}");
        assert!(!text.contains("Network & Access"), "{text}");
        assert!(text.contains("Primary IP"), "{text}");
        assert!(text.contains("Fail2ban"), "{text}");
    }

    #[test]
    fn firewall_status_strip_is_deduped_semantic_and_above_header() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        app.switch_section(app::Section::Firewall);
        app.network.rx = None;
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            firewall: vec![crate::firewall::Rule {
                num: 1,
                to: "80/tcp".into(),
                action: "ALLOW IN".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            }],
            firewall_status: "Status: active".into(),
            firewall_active: true,
            firewall_backend: "ufw".into(),
            ipv6_enabled: false,
            ping_disabled: true,
            docker_guard: "active".into(),
            ..Default::default()
        });
        app.network.last_selected = usize::MAX;
        app.tick = 0;
        let backend = TestBackend::new(150, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert_eq!(text.matches("Backend:").count(), 1, "{text}");
        assert_eq!(text.matches("State:").count(), 1, "{text}");
        assert_eq!(text.matches("IPv6:").count(), 1, "{text}");
        assert_eq!(text.matches("Docker guard:").count(), 1, "{text}");
        assert!(text.contains("IPv6: off"), "{text}");
        let ipv6 = text.find("IPv6: off").unwrap();
        let off_byte = ipv6 + text[ipv6..].find("off").unwrap();
        let off_idx = text[..off_byte].chars().count();
        assert_eq!(buffer.content()[off_idx].fg, crate::tui::theme::MUTED);
        let active_byte = text.find("State: ACTIVE").unwrap() + "State: ".len();
        let active_idx = text[..active_byte].chars().count();
        assert_eq!(buffer.content()[active_idx].fg, crate::tui::theme::OK);

        let rows = frame_lines(&mut app, 150, 30);
        let divider = rows
            .iter()
            .position(|r| {
                r.contains('─')
                    && !r.contains('┌')
                    && !r.contains('┐')
                    && !r.contains('└')
                    && !r.contains('┘')
            })
            .unwrap_or_else(|| panic!("no divider line in {:?}", rows));
        let header = rows
            .iter()
            .position(|r| r.contains("ACTION") && r.contains("USED"))
            .unwrap_or_else(|| panic!("no firewall header in {:?}", rows));
        assert!(divider < header, "{:?}", rows);
        assert!(!rows[divider].contains("ACTION"), "{:?}", rows[divider]);
    }

    fn scrollbar_track_cells(
        buffer: &ratatui::buffer::Buffer,
        width: u16,
        utf8: bool,
        fg: ratatui::style::Color,
        bg: ratatui::style::Color,
    ) -> Vec<(usize, usize)> {
        let chars: &[&str] = if utf8 { &["█", "░"] } else { &["#", "."] };
        buffer
            .content()
            .iter()
            .enumerate()
            .filter_map(|(idx, cell)| {
                if chars.contains(&cell.symbol()) && cell.fg == fg && cell.bg == bg {
                    Some((idx % width as usize, idx / width as usize))
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn packages_installed_40_items_show_unobscured_scrollbar() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(1);
        app.packages.installed_rx = None;
        app.packages.action_rx = None;
        app.packages.installed_loaded = true;
        app.packages.filter.clear();
        app.packages.filter_editing = false;
        app.packages.installed = (0..40)
            .map(|i| crate::packages::InstalledPkg {
                name: format!("pkg{i:02}"),
                version: "1.0-1".into(),
                arch: "amd64".into(),
                summary: "test package description".into(),
                held: false,
            })
            .collect();
        app.packages.installed_last_selected = None;
        app.packages.installed_scroll = 0;
        let backend = TestBackend::new(110, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Installed (40)"), "{text}");
        assert!(text.contains("pkg00"), "{text}");
        let cells = scrollbar_track_cells(
            buffer,
            110,
            app.glyphs.utf8,
            crate::tui::theme::BORDER,
            crate::tui::theme::BG,
        );
        let track_x = cells.iter().map(|(x, _)| *x).max().unwrap();
        let cells: Vec<(usize, usize)> = cells.into_iter().filter(|(x, _)| *x == track_x).collect();
        assert!(cells.len() >= 8, "scrollbar missing: {:?}", cells);
        let min_y = cells.iter().map(|(_, y)| *y).min().unwrap();
        let max_y = cells.iter().map(|(_, y)| *y).max().unwrap();
        assert_eq!(
            cells.len(),
            max_y - min_y + 1,
            "scrollbar track was overwritten: {:?}",
            cells
        );
    }

    #[test]
    fn packages_updates_loading_shows_spinner_in_title_and_body() {
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(0);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.packages.updates_rx = Some(rx);
        app.packages.updates_loaded = false;
        app.packages.updates.clear();
        app.tick = 0;
        let spinner = app.glyphs.spinner(app.tick);
        let rows = frame_lines(&mut app, 110, 30);
        let title = rows
            .iter()
            .find(|r| r.contains("Updates") && !r.contains("Installed"))
            .unwrap_or_else(|| panic!("no Updates title in {:?}", rows));
        assert!(title.contains(spinner), "title lacks spinner: {title}");
        let body = rows
            .iter()
            .find(|r| r.contains("Querying package updates"))
            .unwrap_or_else(|| panic!("no loading body in {:?}", rows));
        assert!(body.contains(spinner), "body lacks spinner: {body}");
    }

    #[test]
    fn confirm_noop_60_lines_shows_scrollbar() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        app.overlay = Some(app::Overlay::Confirm(app::ConfirmModal {
            title: "Long output".into(),
            lines: (0..60)
                .map(|i| format!("line {} of a long read-only output", i))
                .collect(),
            action: app::ConfirmAction::Noop,
            scroll: 0,
        }));
        let backend = TestBackend::new(100, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("[Esc] Close"), "{text}");
        assert!(text.contains("line 0 of a long read-only output"), "{text}");
        let cells = scrollbar_track_cells(
            buffer,
            100,
            app.glyphs.utf8,
            crate::tui::theme::BORDER,
            crate::tui::theme::PANEL_BG,
        );
        let track_x = cells.iter().map(|(x, _)| *x).max().unwrap();
        let cells: Vec<(usize, usize)> = cells.into_iter().filter(|(x, _)| *x == track_x).collect();
        assert!(cells.len() >= 8, "modal scrollbar missing: {:?}", cells);
        let min_y = cells.iter().map(|(_, y)| *y).min().unwrap();
        let max_y = cells.iter().map(|(_, y)| *y).max().unwrap();
        assert_eq!(cells.len(), max_y - min_y + 1, "{:?}", cells);
    }

    fn frame_cells(app: &mut App, width: u16, height: u16) -> (ratatui::buffer::Buffer, String) {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        (buffer, text)
    }

    fn fg_at(buffer: &ratatui::buffer::Buffer, text: &str, needle: &str) -> ratatui::style::Color {
        let byte = text
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} not rendered"));
        let idx = text[..byte].chars().count();
        buffer.content()[idx].fg
    }

    fn fg_after(
        buffer: &ratatui::buffer::Buffer,
        text: &str,
        anchor: &str,
        needle: &str,
    ) -> ratatui::style::Color {
        let anchor_byte = text
            .find(anchor)
            .unwrap_or_else(|| panic!("{anchor} not rendered"));
        let byte = anchor_byte
            + text[anchor_byte..]
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} not rendered after {anchor}"));
        let idx = text[..byte].chars().count();
        buffer.content()[idx].fg
    }

    #[test]
    fn header_dry_run_badge_is_separated_from_the_version() {
        let mut app = test_app();
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        let badge = text.find("[DRY-RUN]").expect("dry-run badge");
        let badge_idx = text[..badge].chars().count();
        let sep = &buffer.content()[badge_idx - 1];
        assert_eq!(sep.symbol(), " ");
        assert_eq!(sep.fg, crate::tui::theme::TEXT);
        assert_ne!(sep.fg, crate::tui::theme::WARN);
        let before = text[..badge].trim_end();
        assert!(
            before.ends_with(&format!("v{}", env!("CARGO_PKG_VERSION"))),
            "{before}"
        );
    }

    #[test]
    fn services_failed_enabled_row_is_red_and_full_table_keeps_enabled_column() {
        let mut app = test_app();
        app.switch_section(app::Section::Services);
        app.services.rx = None;
        app.services.action_rx = None;
        app.services.filter.clear();
        app.services.filter_editing = false;
        app.services.state_filter = crate::services::ServiceStateFilter::All;
        app.services.sort_col = 0;
        app.services.sort_dir = crate::tui::hitmap::SortDir::Asc;
        app.services.rows = (0..40)
            .map(|i| crate::services::ServiceRow {
                unit: format!("unit{i:02}.service"),
                load: "loaded".into(),
                active: if i == 1 { "failed" } else { "active" }.into(),
                sub: if i == 1 { "failed" } else { "running" }.into(),
                description: "test unit".into(),
                enabled: "enabled".into(),
            })
            .collect();
        app.services.selected = 0;
        app.services.last_selected = None;
        app.services.scroll = 0;

        let (buffer, text) = frame_cells(&mut app, 110, 30);
        assert_eq!(
            fg_at(&buffer, &text, "unit01.service"),
            crate::tui::theme::ERR,
            "failed row must be red even when enabled"
        );
        let rows = frame_lines(&mut app, 110, 30);
        let healthy = rows
            .iter()
            .find(|r| r.contains("unit00.service"))
            .unwrap_or_else(|| panic!("no healthy row in {rows:?}"));
        assert!(
            healthy.contains("enabled"),
            "enabled column clipped: {healthy}"
        );

        let cells = scrollbar_track_cells(
            &buffer,
            110,
            app.glyphs.utf8,
            crate::tui::theme::BORDER,
            crate::tui::theme::BG,
        );
        let track_x = cells
            .iter()
            .map(|(x, _)| *x)
            .max()
            .expect("scrollbar track");
        assert!(track_x > 80, "unexpected track column {track_x}");
        let cells: Vec<(usize, usize)> = cells.into_iter().filter(|(x, _)| *x == track_x).collect();
        assert!(cells.len() >= 8, "scrollbar missing: {cells:?}");
        let min_y = cells.iter().map(|(_, y)| *y).min().unwrap();
        let max_y = cells.iter().map(|(_, y)| *y).max().unwrap();
        assert_eq!(
            cells.len(),
            max_y - min_y + 1,
            "track overwritten: {cells:?}"
        );
    }

    #[test]
    fn security_views_render_five_tier_colors() {
        let mut app = test_app();

        // Users: locked warn, NOPASSWD warn, linger enabled green, sessions green.
        app.switch_section(app::Section::Users);
        app.users.accounts = vec![crate::users::UserAccount {
            name: "deploy".into(),
            uid: 1000,
            gid: 1000,
            gecos: "Deploy".into(),
            home: "/home/deploy".into(),
            shell: "/bin/bash".into(),
            groups: vec!["sudo".into()],
            locked: true,
            sudo: crate::users::SudoPolicy::Nopasswd,
            keys: Vec::new(),
            is_root: false,
            is_current: false,
            linger: true,
            sessions: vec!["pts/0".into()],
        }];
        app.users.selected = 0;
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        assert_eq!(
            fg_after(&buffer, &text, "Locked", "yes"),
            crate::tui::theme::WARN,
            "{text}"
        );
        assert_eq!(
            fg_at(&buffer, &text, "NOPASSWD sudo"),
            crate::tui::theme::WARN
        );
        assert_eq!(fg_at(&buffer, &text, "enabled"), crate::tui::theme::OK);
        assert_eq!(fg_at(&buffer, &text, "pts/0"), crate::tui::theme::OK);
        app.users.accounts[0].sudo = crate::users::SudoPolicy::Password;
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        assert_eq!(
            fg_at(&buffer, &text, "Password sudo"),
            crate::tui::theme::ACCENT
        );

        // Fail2ban: active green, banned IPs red.
        app.switch_section(app::Section::Fail2ban);
        app.fail2ban.snapshot = Some(crate::fail2ban::Fail2banSnapshot {
            installed: true,
            active: true,
            jails: vec![crate::fail2ban::JailStatus {
                name: "sshd".into(),
                currently_failed: 2,
                total_failed: 5,
                currently_banned: 2,
                total_banned: 9,
                banned_ips: vec!["10.0.0.1".into(), "10.0.0.2".into()],
            }],
        });
        app.fail2ban.selected = 0;
        app.fail2ban.ip_selected = 0;
        app.fail2ban.last_ip_selected = None;
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        assert_eq!(
            fg_after(&buffer, &text, "fail2ban: ", "active"),
            crate::tui::theme::OK
        );
        assert_eq!(fg_at(&buffer, &text, "10.0.0.2"), crate::tui::theme::ERR);

        // VPN: online handshake green, IPv4 endpoint magenta (Peers tab).
        app.switch_section(app::Section::Vpn);
        app.vpn.snapshot = Some(crate::vpn::VpnSnapshot {
            wg_installed: true,
            configs: Vec::new(),
            boot_enabled: std::collections::BTreeMap::new(),
            wg: vec![crate::vpn::WgInterface {
                name: "wg0".into(),
                public_key: "iface-public".into(),
                listen_port: 51820,
                peers: vec![crate::vpn::WgPeer {
                    public_key: "peer-public".into(),
                    endpoint: "1.2.3.4:51820".into(),
                    allowed_ips: "10.0.0.2/32".into(),
                    latest_handshake: 1,
                    rx_bytes: 1024,
                    tx_bytes: 2048,
                    persistent_keepalive: "25".into(),
                    handshake: crate::vpn::Handshake::Online,
                    age: "12s ago".into(),
                }],
            }],
            tunnels: Vec::new(),
            services: Vec::new(),
            collected: "now".into(),
        });
        if let Some(snap) = app.vpn.snapshot.as_mut() {
            if let Some(iface) = snap.wg.first_mut() {
                let mut second = iface.peers[0].clone();
                second.public_key = "peer-public-2".into();
                second.endpoint = "5.6.7.8:51820".into();
                iface.peers.push(second);
            }
        }
        app.set_active_sub(1);
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        assert_eq!(
            fg_after(&buffer, &text, "peer-public-2", "ONLINE"),
            crate::tui::theme::OK
        );
        assert_eq!(
            fg_at(&buffer, &text, "5.6.7.8:51820"),
            crate::tui::theme::ipv4().fg.unwrap()
        );

        // Certs: a critical certificate is red (the first entry is the
        // selected one, so it stays inverted and the critical is second).
        app.switch_section(app::Section::Certs);
        let cert = |cn: &str, days: i64, urgency: crate::ssl::Urgency| crate::ssl::CertInfo {
            subject_cn: cn.into(),
            issuer_cn: "Demo CA".into(),
            sans: vec![cn.into()],
            not_before: None,
            not_after: None,
            days_left: days,
            urgency,
            source: format!("/etc/ssl/{cn}.pem"),
            verified: Some(true),
        };
        app.ssl_view.certs = vec![
            cert("ok.example.com", 90, crate::ssl::Urgency::Ok),
            cert("demo.example.com", 5, crate::ssl::Urgency::Critical),
        ];
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        assert_eq!(fg_at(&buffer, &text, "[CRITICAL]"), crate::tui::theme::ERR);

        // Security Audit: PASS green, WARN amber, FAIL red.
        app.switch_section(app::Section::Audit);
        let check = |id: &str, status: crate::secaudit::AuditStatus| crate::secaudit::AuditCheck {
            id: id.into(),
            category: "SSH".into(),
            title: format!("check {id}"),
            status,
            weight: 10,
            detail: "detail".into(),
            fix: None,
        };
        app.secaudit.report = Some(crate::secaudit::SecurityAuditReport {
            score: 84,
            max_score: 100,
            checks: vec![
                check("pass", crate::secaudit::AuditStatus::Pass),
                check("warn", crate::secaudit::AuditStatus::Warn),
                check("fail", crate::secaudit::AuditStatus::Fail),
            ],
        });
        app.secaudit.selected = 1;
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        assert_eq!(fg_at(&buffer, &text, "[PASS]"), crate::tui::theme::OK);
        assert_eq!(fg_at(&buffer, &text, "[FAIL]"), crate::tui::theme::ERR);
        app.secaudit.selected = 2;
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        assert_eq!(fg_at(&buffer, &text, "[WARN]"), crate::tui::theme::WARN);

        // Proxy: a benign OFF is muted, never red. Select another row so the
        // status row renders in its resting semantic color.
        app.switch_section(app::Section::Proxy);
        app.settings.proxy_enabled = "false".into();
        app.proxy_view.selected = 1;
        app.proxy_view.last_selected = Some(1);
        let (buffer, text) = frame_cells(&mut app, 120, 30);
        let off = fg_after(&buffer, &text, "Status", "OFF");
        assert_eq!(off, crate::tui::theme::MUTED);
        assert_ne!(off, crate::tui::theme::ERR);
    }

    #[test]
    fn async_views_show_spinners_while_their_jobs_run() {
        let mut app = test_app();
        app.tick = 0;
        let spinner = app.glyphs.spinner(app.tick).to_string();

        let has_spinner = |app: &mut App, needle: &str| {
            let rows = frame_lines(app, 120, 30);
            assert!(
                rows.iter()
                    .any(|r| r.contains(needle) && r.contains(&spinner)),
                "{needle} title lacks spinner {spinner}: {rows:?}"
            );
        };

        app.switch_section(app::Section::Users);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.users.rx = Some(rx);
        has_spinner(&mut app, "Accounts");

        app.switch_section(app::Section::Fail2ban);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.fail2ban.rx = Some(rx);
        has_spinner(&mut app, "Jails");

        app.switch_section(app::Section::Vpn);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.vpn.rx = Some(rx);
        has_spinner(&mut app, "VPN / WireGuard");

        app.switch_section(app::Section::Certs);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.ssl_view.rx = Some(rx);
        has_spinner(&mut app, "SSL / TLS Radar");

        app.switch_section(app::Section::Audit);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.secaudit.rx = Some(rx);
        has_spinner(&mut app, "Security Audit");
    }

    #[test]
    fn interfaces_color_down_by_configuration_and_up_green() {
        let mut app = test_app();
        app.switch_section(app::Section::Interfaces);
        app.network.rx = None;
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            interfaces: vec![
                crate::netinfo::Iface {
                    name: "eth0".into(),
                    up: true,
                    ipv4: vec!["192.168.1.5".into()],
                    mac: "aa:bb:cc:dd:ee:ff".into(),
                    mtu: 1500,
                    ..Default::default()
                },
                crate::netinfo::Iface {
                    name: "wlp9s0".into(),
                    up: false,
                    mtu: 1500,
                    ..Default::default()
                },
                crate::netinfo::Iface {
                    name: "eth1".into(),
                    up: false,
                    ipv4: vec!["10.0.0.9".into()],
                    mtu: 1500,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        app.network.iface_selected = 0;
        app.network.iface_last_selected = None;

        let (buffer, text) = frame_cells(&mut app, 120, 30);
        let cell = |anchor: &str, needle: &str| -> ratatui::style::Color {
            let a = text
                .find(anchor)
                .unwrap_or_else(|| panic!("{anchor} not rendered"));
            let b = a + text[a..]
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} not rendered after {anchor}"));
            buffer.content()[text[..b].chars().count()].fg
        };
        assert_eq!(cell("eth0", "UP"), crate::tui::theme::OK);
        // Unconfigured NIC: benign down, muted (never alarming red).
        assert_eq!(cell("wlp9s0", "DOWN"), crate::tui::theme::MUTED);
        // Down while carrying addresses is a real outage.
        assert_eq!(cell("eth1", "DOWN"), crate::tui::theme::ERR);
    }

    #[test]
    fn ssh_config_colors_every_directive_and_divides_the_status_strip() {
        let mut app = test_app();
        app.switch_section(app::Section::Ssh);
        app.ssh_sub = 0;
        app.ssh_view.rx = None;
        app.ssh_view.load = Some(crate::sshcfg::SshConfigLoad {
            config: crate::sshcfg::SshConfig::default(),
            effective: true,
            penalty_supported: true,
            active: true,
            ssh_client: None,
            guard_active: false,
            has_authorized_keys: false,
        });
        let draft = crate::sshcfg::SshConfig {
            pubkey_authentication: "no".into(),
            permit_empty_passwords: "yes".into(),
            allow_users: String::new(),
            ..Default::default()
        };
        app.ssh_view.draft = draft.clone();
        app.ssh_view.loaded = draft;
        app.ssh_view.selected = 0;

        let rows = frame_lines(&mut app, 120, 32);
        let strip_y = rows
            .iter()
            .position(|r| r.contains("sshd:"))
            .unwrap_or_else(|| panic!("no status strip in {rows:?}"));
        let port_y = rows
            .iter()
            .position(|r| r.contains("Port"))
            .unwrap_or_else(|| panic!("no Port directive in {rows:?}"));
        let divider_y = (strip_y + 1..port_y)
            .find(|&y| {
                let inner = content_part(&rows[y]);
                let inner = inner.trim_matches(['│', ' ']);
                !inner.is_empty() && inner.chars().all(|c| c == '─')
            })
            .unwrap_or_else(|| panic!("no divider between strip and directives: {rows:?}"));
        assert!(divider_y > strip_y && divider_y < port_y);

        let (buffer, text) = frame_cells(&mut app, 120, 32);
        let fg_after = |anchor: &str, needle: &str| -> ratatui::style::Color {
            let a = text
                .find(anchor)
                .unwrap_or_else(|| panic!("{anchor} not rendered"));
            let b = a + text[a..]
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} not rendered after {anchor}"));
            buffer.content()[text[..b].chars().count()].fg
        };
        assert_eq!(fg_after("AllowUsers", "(unset)"), crate::tui::theme::MUTED);
        assert_eq!(
            fg_after("PermitEmptyPasswords", "yes"),
            crate::tui::theme::ERR
        );
        assert_eq!(
            fg_after("PubkeyAuthentication", "no"),
            crate::tui::theme::WARN
        );
    }

    #[test]
    fn setup_action_bar_and_preset_flow_open_the_plan() {
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        let text = frame_text(&mut app, 120, 30);
        for needle in [
            "[r] Review & Apply (",
            "[p] Presets",
            "[k] Packages",
            "[/] Filter",
            "[R] Reset",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('p'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(matches!(app.overlay, Some(app::Overlay::Presets(_))));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(app.overlay, Some(app::Overlay::Plan(_))),
            "preset r must go straight to the plan: {:?}",
            app.overlay
        );
    }

    #[test]
    fn plan_modal_pins_its_actions_even_when_the_plan_is_long() {
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        app.overlay = Some(app::Overlay::Plan(app::PlanModal { scroll: 0 }));
        let text = frame_text(&mut app, 120, 20);
        assert!(text.contains("[Enter] Apply Now"), "{text}");
        assert!(text.contains("[Esc] Back"), "{text}");
    }

    #[test]
    fn about_install_banner_and_actions_follow_install_status() {
        use crate::selfupdate::InstallStatus;
        let mut app = test_app();
        app.switch_section(app::Section::About);
        app.tools.update.install_status = InstallStatus::NotInstalled;
        app.tools.update.current_exe = "/tmp/temper".into();
        app.tools.update.latest = None;
        app.tools.update.message.clear();
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        assert!(text.contains("temper is not installed"), "{text}");
        assert!(text.contains("[I] Install"), "{text}");
        assert!(!text.contains("[U] Update"), "{text}");
        let byte = text.find("temper is not installed").unwrap();
        assert_eq!(
            buffer.content()[text[..byte].chars().count()].fg,
            crate::tui::theme::WARN
        );

        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('I'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.section, app::Section::About, "I must not close About");
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.action, app::ConfirmAction::InstallBinary)
            }
            other => panic!("expected install confirmation, got {other:?}"),
        }
        app.overlay = None;

        app.tools.update.install_status = InstallStatus::Installed;
        let text = frame_text(&mut app, 120, 34);
        assert!(!text.contains("temper is not installed"), "{text}");
        assert!(!text.contains("[I] Install"), "{text}");
        assert!(!text.contains("[I] Reinstall"), "{text}");
    }

    #[test]
    fn about_update_install_poll_clears_latest_and_turns_green() {
        let mut app = test_app();
        app.switch_section(app::Section::About);
        app.tools.update.latest = Some("0.6.0-pre.8".into());
        app.tools.update.installing = true;
        let (tx, rx) = std::sync::mpsc::channel();
        app.tools.update.install_rx = Some(rx);
        tx.send(Ok("0.6.0-pre.8".to_string())).unwrap();
        app.poll_background();
        assert_eq!(app.tools.update.latest, None);
        assert!(
            app.tools.update.message.contains("Updated to v0.6.0-pre.8"),
            "{}",
            app.tools.update.message
        );
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        let a = text.find("Updates").expect("Updates row");
        let b = a + text[a..].find("Updated to v0.6.0-pre.8").unwrap();
        assert_eq!(
            buffer.content()[text[..b].chars().count()].fg,
            crate::tui::theme::OK
        );
    }

    #[test]
    fn diagnostics_audit_trail_and_users_render_action_bars() {
        let mut app = test_app();
        app.switch_section(app::Section::Diagnostics);
        for sub in 0..3 {
            app.diagnostics_sub = sub;
            let text = frame_text(&mut app, 120, 30);
            assert!(text.contains("[r] Refresh"), "sub {sub}: {text}");
        }
        app.switch_section(app::Section::State);
        app.state_sub = 2;
        let text = frame_text(&mut app, 120, 30);
        for needle in ["[f] Filter", "[o] Sort", "[O] Dir", "[r] Refresh"] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        app.switch_section(app::Section::Users);
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("[s] System"), "{text}");
        assert!(text.contains("[r] Refresh"), "{text}");
    }

    #[test]
    fn packages_repos_table_controls_and_protection() {
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(2);
        app.packages.repos_rx = None;
        app.packages.repos_loaded = true;
        app.packages.filter.clear();
        app.packages.filter_editing = false;
        app.packages.repos = vec![
            crate::packages::RepoEntry {
                source: "/etc/apt/sources.list".into(),
                kind: "deb".into(),
                name: "deb.debian.org/noble".into(),
                detail: "https://deb.debian.org/debian".into(),
                enabled: true,
                raw: "deb https://deb.debian.org/debian noble main".into(),
            },
            crate::packages::RepoEntry {
                source: "/etc/apt/sources.list.d/brave.list".into(),
                kind: "deb".into(),
                name: "brave-browser".into(),
                detail: "https://brave-browser-apt-release.example.com".into(),
                enabled: false,
                raw: "deb https://brave-browser-apt-release.example.com stable main".into(),
            },
        ];
        app.packages.repo_selected = 0;
        app.packages.repo_last_selected = None;
        app.packages.repos_scroll = 0;

        let text = frame_text(&mut app, 140, 30);
        for needle in [
            "STATE",
            "TYPE",
            "REPO",
            "SOURCE / URL",
            "File:",
            "URL:",
            "[t] Toggle",
            "[v] View",
            "[a] Add",
            "[x] Remove",
            "[o] Sort",
            "[r] Ref",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(text.contains("enabled"), "{text}");
        assert!(text.contains("disabled"), "{text}");

        // Clicking the REPO header flips the sort direction.
        let before = app.packages.repo_sort_dir;
        app.handle_hit(crate::tui::hitmap::HitAction::SortColumn(2));
        assert_ne!(app.packages.repo_sort_dir, before);

        // t opens the toggle confirmation.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('t'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(matches!(
                    modal.action,
                    app::ConfirmAction::RepoToggle { .. }
                ))
            }
            other => panic!("expected repo toggle confirmation, got {other:?}"),
        }
        app.overlay = None;

        // A protected repo refuses removal with a warning, no confirmation.
        app.packages.repo_selected = 0;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert!(
            app.status
                .as_ref()
                .map(|s| s.text.contains("protected"))
                .unwrap_or(false),
            "{:?}",
            app.status
        );

        // A third-party repo opens the remove confirmation.
        app.packages.repo_selected = 1;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(matches!(
                    modal.action,
                    app::ConfirmAction::RepoRemove { .. }
                ))
            }
            other => panic!("expected repo remove confirmation, got {other:?}"),
        }
    }

    #[test]
    fn setup_all_none_keys_work_from_the_tree() {
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        app.setup.focus = app::Focus::Tree;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('n'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.selection_count(), 0);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('a'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.selection_count(), 9);
    }

    #[test]
    fn users_details_system_toggle_key_works() {
        let mut app = test_app();
        app.switch_section(app::Section::Users);
        app.users.accounts = vec![crate::users::UserAccount {
            name: "root".into(),
            uid: 0,
            gid: 0,
            gecos: "root".into(),
            home: "/root".into(),
            shell: "/bin/bash".into(),
            groups: vec!["root".into()],
            locked: false,
            sudo: crate::users::SudoPolicy::None,
            keys: Vec::new(),
            is_root: true,
            is_current: false,
            linger: false,
            sessions: Vec::new(),
        }];
        app.users.focus = app::UsersFocus::Details;
        let before = app.users.show_system;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('s'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_ne!(app.users.show_system, before);
    }

    #[test]
    fn about_styles_installed_message_green() {
        let mut app = test_app();
        app.switch_section(app::Section::About);
        app.tools.update.message = "Installed temper to /usr/local/bin/temper".into();
        app.tools.update.checking = false;
        app.tools.update.installing = false;
        app.tools.update.installing_binary = false;
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        let a = text.find("Updates").expect("Updates row");
        let b = a + text[a..].find("Installed temper").unwrap();
        assert_eq!(
            buffer.content()[text[..b].chars().count()].fg,
            crate::tui::theme::OK
        );
    }

    fn assert_header_divider(app: &mut App, header: &str) {
        let rows = frame_lines(app, 120, 34);
        let y = rows
            .iter()
            .position(|r| r.contains(header))
            .unwrap_or_else(|| panic!("no {header} header: {rows:?}"));
        assert!(
            rows.get(y + 1).map(|r| r.contains('─')).unwrap_or(false),
            "no divider under {header}: {:?}",
            rows.get(y + 1)
        );
    }

    #[test]
    fn storage_mounts_hide_virtual_filesystems_and_toggle() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Storage);
        app.set_active_sub(1);
        app.storage.snapshot = Some(crate::storage::StorageSnapshot {
            mounts: vec![
                crate::storage::MountRow {
                    source: "/dev/sda1".into(),
                    target: "/".into(),
                    fstype: "ext4".into(),
                    options: "rw,relatime".into(),
                    mounted: true,
                    in_fstab: true,
                },
                crate::storage::MountRow {
                    source: "proc".into(),
                    target: "/proc".into(),
                    fstype: "proc".into(),
                    options: "rw,nosuid".into(),
                    mounted: true,
                    in_fstab: false,
                },
                crate::storage::MountRow {
                    source: "tmpfs".into(),
                    target: "/run".into(),
                    fstype: "tmpfs".into(),
                    options: "rw".into(),
                    mounted: true,
                    in_fstab: false,
                },
            ],
            ..Default::default()
        });
        app.storage.mounts_selected = 0;
        app.storage.mounts_last_selected = None;
        app.storage.mounts_scroll = 0;

        let text = frame_text(&mut app, 120, 30);
        for header in ["TARGET", "STATE", "SOURCE", "FSTYPE", "OPTIONS"] {
            assert!(text.contains(header), "{header}: {text}");
        }
        assert!(text.contains("[v] Virtual: OFF"), "{text}");
        assert!(text.contains("Options:"), "{text}");
        assert!(!text.contains("/proc"), "{text}");
        assert!(!text.contains("/run"), "{text}");

        app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("[v] Virtual: ON"), "{text}");
        assert!(text.contains("/proc"), "{text}");
        assert!(text.contains("/run"), "{text}");
    }

    #[test]
    fn remaining_views_render_aligned_headers_with_dividers() {
        let mut app = test_app();

        app.switch_section(app::Section::Packages);
        app.set_active_sub(0);
        app.packages.updates_loaded = true;
        app.packages.updates = vec![crate::packages::UpdatePkg {
            name: "curl".into(),
            current: "8.5.0-1".into(),
            candidate: "8.5.0-2".into(),
            repo: "updates".into(),
            security: false,
        }];
        assert_header_divider(&mut app, "CANDIDATE");

        app.set_active_sub(1);
        app.packages.installed_loaded = true;
        app.packages.installed = vec![crate::packages::InstalledPkg {
            name: "nginx".into(),
            version: "1.24.0-1".into(),
            arch: "amd64".into(),
            summary: "web server".into(),
            held: false,
        }];
        assert_header_divider(&mut app, "SUMMARY");

        app.switch_section(app::Section::Cron);
        app.cron_sub = 0;
        app.tools.cron.managed = vec![crate::cronjobs::ManagedCron {
            slug: "backup".into(),
            path: "/etc/cron.d/temper-backup".into(),
            schedule: "0 3 * * *".into(),
            user: "root".into(),
            command: "/usr/local/bin/backup".into(),
            enabled: true,
        }];
        assert_header_divider(&mut app, "SCHEDULE");

        app.cron_sub = 1;
        app.tools.cron.timers = vec![crate::cronjobs::TimerRow {
            unit: "logrotate.timer".into(),
            next: "soon".into(),
            left: "1h".into(),
            last: "yesterday".into(),
            passed: "5m".into(),
            activates: "logrotate.service".into(),
            active: true,
            enabled: true,
        }];
        assert_header_divider(&mut app, "ACTIVATES");

        app.switch_section(app::Section::Containers);
        app.set_active_sub(1);
        app.containers.rows = vec![crate::containers::ContainerRow {
            runtime: "docker".into(),
            owner: "root".into(),
            id: "abc123def456".into(),
            name: "web".into(),
            image: "nginx:latest".into(),
            state: "running".into(),
            status: "Up 2 hours".into(),
            ports: "80/tcp".into(),
        }];
        assert_header_divider(&mut app, "RUNTIME");

        app.set_active_sub(2);
        app.containers.images_loaded = true;
        app.containers.images = vec![crate::containers::ImageRow {
            runtime: "docker".into(),
            owner: "root".into(),
            id: "sha256:abc123def456".into(),
            repo: "nginx".into(),
            tag: "latest".into(),
            size: "100MB".into(),
            created: "2 days ago".into(),
        }];
        assert_header_divider(&mut app, "CREATED");

        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 1;
        app.kernel.modules_loaded = true;
        app.kernel.modules = vec![crate::kernel::ModuleRow {
            name: "tun".into(),
            size: 4096,
            used_by: "openvpn".into(),
        }];
        assert_header_divider(&mut app, "MODULE");

        app.switch_section(app::Section::Interfaces);
        app.interfaces_sub = 1;
        app.network.routes = vec![crate::netcfg::RouteRow {
            dest: "default".into(),
            via: "192.168.1.1".into(),
            dev: "eth0".into(),
            proto: "dhcp".into(),
            metric: "100".into(),
            raw: "default via 192.168.1.1 dev eth0 proto dhcp metric 100".into(),
        }];
        assert_header_divider(&mut app, "GATEWAY");

        app.interfaces_sub = 2;
        app.network.arp = vec![crate::netcfg::ArpRow {
            ip: "192.168.1.1".into(),
            dev: "eth0".into(),
            lladdr: "aa:bb:cc:dd:ee:ff".into(),
            state: "REACHABLE".into(),
        }];
        assert_header_divider(&mut app, "MAC ADDRESS");

        app.switch_section(app::Section::Ssh);
        app.ssh_sub = 1;
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            logins: vec![crate::logs::LoginEvent {
                accepted: true,
                user: "root".into(),
                source_ip: "203.0.113.4".into(),
                method: "publickey".into(),
                time: "Dec 20 12:00:00".into(),
            }],
            ..Default::default()
        });
        assert_header_divider(&mut app, "SOURCE IP");
    }

    #[test]
    fn packages_repos_esc_clears_the_filter_before_the_sidebar() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(2);
        app.packages.filter = crate::tui::widgets::input::TextInput::new("docker");
        app.packages.repo_selected = 3;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.packages.filter.value().is_empty());
        assert_eq!(app.packages.repo_selected, 0);
        assert_eq!(app.nav_focus, app::NavFocus::Content);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.nav_focus, app::NavFocus::Sidebar);
    }

    #[test]
    fn import_export_uses_row_navigation_without_next_format() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Presets);
        let text = frame_text(&mut app, 120, 30);
        assert!(!text.contains("[f] Next format"), "{text}");
        assert!(text.contains("[Enter] Select/Run"), "{text}");
        assert_eq!(app.sync_view.format, app::SyncFormat::Json);
        app.sync_view.focus = app::SyncFocus::Controls;
        app.sync_view.selected = 1;
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.sync_view.format, app::SyncFormat::Env);
    }

    #[test]
    fn setup_group_labels_are_bold_accent_and_distinct_from_children() {
        use ratatui::style::Modifier;
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        let (buffer, text) = frame_cells(&mut app, 120, 40);
        let rows = frame_lines(&mut app, 120, 40);
        let width = 120usize;
        let cell_at = |row: &str, needle: &str, extra: usize| {
            let byte = row.find(needle).unwrap();
            let x = row[..byte].chars().count() + extra;
            let y = rows.iter().position(|r| r == row).unwrap();
            &buffer.content()[y * width + x]
        };
        let group_row = rows
            .iter()
            .find(|r| r.contains("▼ ") && r.contains('─'))
            .unwrap_or_else(|| panic!("no group row: {rows:?}"))
            .clone();
        let group_cell = cell_at(&group_row, "▼ ", 2);
        assert_eq!(group_cell.fg, crate::tui::theme::ACCENT, "{group_row}");
        assert!(group_cell.modifier.contains(Modifier::BOLD), "{group_row}");
        let child_row = rows
            .iter()
            .find(|r| r.contains("├─ ") || r.contains("└─ ") || r.contains("• "))
            .unwrap_or_else(|| panic!("no child row: {rows:?}"))
            .clone();
        let connector = if child_row.contains("├─ ") {
            "├─ "
        } else if child_row.contains("└─ ") {
            "└─ "
        } else {
            "• "
        };
        let child_cell = cell_at(&child_row, connector, 2);
        assert!(
            child_cell.fg != crate::tui::theme::ACCENT
                || !child_cell.modifier.contains(Modifier::BOLD),
            "child should not look like a group header: {child_row}"
        );
        let _ = text;
    }

    #[test]
    fn fail2ban_missing_dependency_is_guided_once_with_config_subtab() {
        let mut app = test_app();
        app.switch_section(app::Section::Fail2ban);
        app.fail2ban.snapshot = Some(crate::fail2ban::Fail2banSnapshot {
            installed: false,
            active: false,
            jails: Vec::new(),
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("Jails"), "{text}");
        assert!(text.contains("Config"), "{text}");
        assert!(text.contains("[I] Install fail2ban"), "{text}");
        assert!(!text.contains("[b] Ban IP"), "{text}");
        assert!(
            text.matches("not installed").count() <= 1,
            "duplicated missing-dependency text: {text}"
        );
        app.set_active_sub(1);
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("99-temper.local"), "{text}");
        assert!(text.contains("Backend"), "{text}");
        assert!(text.contains("[a] Apply & Reload"), "{text}");
        assert!(text.contains("[g] Ignore SSH IP"), "{text}");
        assert!(!text.contains("[i] Ignore SSH IP"), "{text}");
    }

    #[test]
    fn dns_view_offers_presets_and_mode_switch_in_both_modes() {
        let mut app = test_app();
        app.switch_section(app::Section::DnsHosts);
        app.dns_sub = 0;
        app.dns_hosts.snapshot = Some(crate::dns::DnsSnapshot {
            resolved_active: true,
            mode: crate::dns::DnsMode::SystemdResolved,
            resolved_installed: true,
            ..Default::default()
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("[P] Presets"), "{text}");
        assert!(text.contains("[m] Switch Mode"), "{text}");
        assert!(text.contains("systemd-resolved"), "{text}");
        app.dns_hosts.snapshot = Some(crate::dns::DnsSnapshot {
            resolved_active: false,
            mode: crate::dns::DnsMode::PlainResolvConf,
            resolved_installed: true,
            resolv_is_symlink: false,
            ..Default::default()
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("[P] Presets"), "{text}");
        assert!(text.contains("[m] Switch Mode"), "{text}");
        assert!(text.contains("Plain /etc/resolv.conf"), "{text}");

        // "Keep systemd-resolved" is a no-op: it must not start a worker.
        app.dns_hosts.snapshot = Some(crate::dns::DnsSnapshot {
            resolved_active: true,
            mode: crate::dns::DnsMode::SystemdResolved,
            resolved_installed: true,
            ..Default::default()
        });
        app.dns_hosts.action_rx = None;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('m'),
            crossterm::event::KeyModifiers::NONE,
        ));
        let keep = app.dns_mode_options().len() - 1;
        app.overlay = Some(app::Overlay::DnsMode(app::DnsModeModal { selected: keep }));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert!(app.dns_hosts.action_rx.is_none());
    }

    #[test]
    fn missing_dependencies_render_guided_actions() {
        let mut app = test_app();

        app.switch_section(app::Section::Certs);
        app.ssl_view.certbot = Some(crate::ssl::CertbotStatus {
            installed: false,
            timer_active: false,
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("certbot is not installed"), "{text}");
        assert!(text.contains("[I] Install certbot"), "{text}");

        app.switch_section(app::Section::Vpn);
        app.vpn.snapshot = Some(crate::vpn::VpnSnapshot {
            wg_installed: false,
            ..Default::default()
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("wireguard-tools"), "{text}");
        assert!(text.contains("[I] Install WireGuard"), "{text}");

        app.switch_section(app::Section::Firewall);
        app.network.snapshot = Some(crate::netinfo::NetworkSnapshot {
            firewall_backend: "none".into(),
            ..Default::default()
        });
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("No firewall backend detected"), "{text}");
        assert!(text.contains("[I] Install firewall"), "{text}");

        app.switch_section(app::Section::Containers);
        app.set_active_sub(3);
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot::default());
        let text = frame_text(&mut app, 120, 30);
        assert!(
            text.contains("Neither Docker nor Podman is installed"),
            "{text}"
        );
        assert!(text.contains("[I] Install Podman"), "{text}");
        assert!(text.contains("[D] Install Docker"), "{text}");

        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 2;
        app.kernel.limits = Some(crate::kernel::LimitsSnapshot::default());
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("tuned is not installed"), "{text}");
        assert!(text.contains("[I] Install tuned"), "{text}");
        for needle in ["[Enter] Edit/Toggle", "[r] Refresh"] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(!text.contains("[b] Toggle BBR"), "{text}");
        assert!(!text.contains("[j] Journald limits"), "{text}");
        assert!(!text.contains("[l] File limits"), "{text}");

        app.switch_section(app::Section::Storage);
        app.set_active_sub(2);
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("ZRAM:"), "{text}");
        assert!(text.contains("[z] Configure ZRAM"), "{text}");

        app.switch_section(app::Section::Packages);
        app.set_active_sub(0);
        let text = frame_text(&mut app, 160, 30);
        assert!(text.contains("[k] Curated"), "{text}");
        assert!(text.contains("[A] Auto"), "{text}");
        // Fedora never gets the EPEL action; RHEL-family non-Fedora does.
        app.env.os_family = "rhel".into();
        app.env.os_id = "fedora".into();
        app.env.os_pretty_name = "Fedora 45".into();
        let text = frame_text(&mut app, 160, 30);
        assert!(!text.contains("[E] EPEL"), "{text}");
        app.env.os_id = "rocky".into();
        app.env.os_pretty_name = "Rocky Linux 9".into();
        let text = frame_text(&mut app, 160, 30);
        assert!(text.contains("[E] EPEL"), "{text}");
    }

    #[test]
    fn about_restart_pending_hides_install_and_shows_green_banner() {
        use crate::selfupdate::InstallStatus;
        let mut app = test_app();
        app.switch_section(app::Section::About);
        app.tools.update.install_status = InstallStatus::RestartPending;
        app.tools.update.current_exe = "/usr/local/bin/temper (deleted)".into();
        app.tools.update.latest = None;
        let (buffer, text) = frame_cells(&mut app, 120, 34);
        assert!(text.contains("Installed (restart required)"), "{text}");
        assert!(
            text.contains("restart temper to run the new version"),
            "{text}"
        );
        assert!(!text.contains("[I] Reinstall"), "{text}");
        let byte = text.find("restart temper to run").unwrap();
        assert_eq!(
            buffer.content()[text[..byte].chars().count()].fg,
            crate::tui::theme::OK
        );
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('I'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
    }

    #[test]
    fn refresh_key_keeps_the_in_flight_receiver() {
        let mut app = test_app();
        app.switch_section(app::Section::Interfaces);
        app.interfaces_sub = 1;
        let (tx, rx) = std::sync::mpsc::channel::<Vec<crate::netcfg::RouteRow>>();
        app.network.routes_rx = Some(rx);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(
            app.status
                .as_ref()
                .map(|s| s.text.contains("already in progress"))
                .unwrap_or(false),
            "{:?}",
            app.status
        );
        // The original receiver is still installed: its result is accepted.
        tx.send(vec![crate::netcfg::RouteRow {
            dest: "default".into(),
            via: "192.0.2.1".into(),
            dev: "eth0".into(),
            proto: "static".into(),
            metric: "100".into(),
            raw: "default via 192.0.2.1 dev eth0".into(),
        }])
        .unwrap();
        app.poll_background();
        assert_eq!(app.network.routes.len(), 1);
        assert_eq!(app.network.routes[0].dest, "default");
    }

    #[test]
    fn security_audit_recommends_targets_for_warn_and_fail() {
        use crate::secaudit::{evaluate_audit, AuditProbe, AuditStatus, MacProbe, SshPermIssue};
        use std::collections::BTreeMap;

        let synthetic = |ssh_effective: BTreeMap<String, String>,
                         mac: MacProbe,
                         shadow: Option<String>| AuditProbe {
            euid_root: false,
            ssh_effective,
            firewall_status: "Status: inactive (synthetic)".into(),
            firewall_backend: "firewalld".into(),
            fail2ban_active: false,
            fail2ban_installed: true,
            mac,
            auto_updates_active: false,
            auto_updates_fix_unit: Some("dnf5-automatic.timer".into()),
            listen_ports: vec![crate::netinfo::ListenPort {
                port: 3306,
                proto: "tcp".into(),
                bind: "0.0.0.0".into(),
                ..Default::default()
            }],
            firewall_port_map: BTreeMap::new(),
            passwd: "root:x:0:0:root:/root:/bin/bash\nevil:x:0:0:evil:/root:/bin/sh\n".into(),
            shadow,
            ssh_perm_issues: vec![
                SshPermIssue {
                    path: "/root/.ssh".into(),
                    is_key: false,
                    mode: 0o755,
                },
                SshPermIssue {
                    path: "/root/.ssh/authorized_keys".into(),
                    is_key: true,
                    mode: 0o644,
                },
            ],
            sysctl_values: BTreeMap::new(),
        };

        let fail_ssh = BTreeMap::from([
            ("permitrootlogin".to_string(), "yes".to_string()),
            ("passwordauthentication".to_string(), "yes".to_string()),
            ("permitemptypasswords".to_string(), "yes".to_string()),
            ("maxauthtries".to_string(), "9".to_string()),
        ]);

        let mut reports = Vec::new();
        reports.push(evaluate_audit(&synthetic(
            fail_ssh.clone(),
            MacProbe {
                kind: crate::mac::MacKind::SeLinux,
                selinux_mode: "Disabled".into(),
                policy_type: "targeted".into(),
                apparmor_active: false,
                apparmor_enforced: 0,
            },
            Some("backdoor::1:2:3:4:5:6:7\n".into()),
        )));
        // Unknown SSH values, unreadable shadow and permissive SELinux.
        reports.push(evaluate_audit(&synthetic(
            BTreeMap::new(),
            MacProbe {
                kind: crate::mac::MacKind::SeLinux,
                selinux_mode: "Permissive".into(),
                policy_type: "targeted".into(),
                apparmor_active: false,
                apparmor_enforced: 0,
            },
            None,
        )));
        // AppArmor warn branches (inactive and active without enforced profiles).
        for (active, enforced) in [(false, 0), (true, 0)] {
            reports.push(evaluate_audit(&synthetic(
                BTreeMap::new(),
                MacProbe {
                    kind: crate::mac::MacKind::AppArmor,
                    selinux_mode: "Disabled".into(),
                    policy_type: "targeted".into(),
                    apparmor_active: active,
                    apparmor_enforced: enforced,
                },
                None,
            )));
        }
        // Wrong (non-empty) sysctl values exercise the current-value branch.
        let mut bad_sysctl = synthetic(fail_ssh, MacProbe::default(), Some(String::new()));
        bad_sysctl.sysctl_values = BTreeMap::from([
            ("net.ipv4.tcp_syncookies".to_string(), "0".to_string()),
            (
                "net.ipv4.icmp_echo_ignore_broadcasts".to_string(),
                "0".to_string(),
            ),
            ("kernel.kptr_restrict".to_string(), "0".to_string()),
        ]);
        reports.push(evaluate_audit(&bad_sysctl));

        let mut checked = 0;
        let mut seen = std::collections::BTreeSet::new();
        for report in &reports {
            for check in &report.checks {
                seen.insert(check.id.clone());
                if matches!(check.status, AuditStatus::Warn | AuditStatus::Fail) {
                    checked += 1;
                    assert!(
                        check.detail.contains("recommended:"),
                        "{}: {}",
                        check.id,
                        check.detail
                    );
                }
            }
        }
        for id in [
            "ssh-root",
            "ssh-password",
            "ssh-empty",
            "ssh-max-auth",
            "firewall",
            "fail2ban",
            "mac",
            "auto-updates",
            "exposed-3306",
            "uid0",
            "empty-passwords",
            "ssh-perm-/root/.ssh",
            "key-perm-/root/.ssh/authorized_keys",
            "sysctl-syncookies",
            "sysctl-icmp-broadcast",
            "sysctl-kptr",
        ] {
            assert!(seen.contains(id), "missing audit check {id}");
        }
        assert!(checked > 0, "the audit should report at least one issue");
        // Evaluation consumes the synthetic observation, proving no live host
        // command is needed to exercise every WARN/FAIL branch.
        let fw_check = reports[0]
            .checks
            .iter()
            .find(|c| c.id == "firewall")
            .expect("firewall check");
        assert!(
            fw_check.detail.contains("(synthetic)"),
            "{}",
            fw_check.detail
        );
    }

    #[test]
    fn setup_dirty_markers_follow_the_applied_baseline() {
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        app.applied_settings = app.settings.clone();
        app.applied_modules = [false; 9];
        let text = frame_text(&mut app, 140, 40);
        assert!(
            !text.contains('●'),
            "a fresh applied setup has no dots: {text}"
        );
        assert!(
            !text.contains(" applied"),
            "no module should claim applied yet: {text}"
        );
        app.applied_modules[app.setup.module_idx] = true;
        let rows = frame_lines(&mut app, 140, 40);
        let applied_line = rows
            .iter()
            .find(|line| line.contains("applied"))
            .unwrap_or_else(|| panic!("applied module badge missing: {}", rows.join("\n")));
        assert!(
            !applied_line.contains("applied ✓"),
            "applied badge must not duplicate a check mark: {applied_line}"
        );
        assert!(
            applied_line.matches('✓').count() <= 1,
            "duplicate check mark in applied row: {applied_line}"
        );
        let meta = app
            .current_tree_rows()
            .into_iter()
            .find_map(|row| match row {
                crate::tui::meta::TreeRow::Setting { meta, .. } => Some(meta),
                _ => None,
            })
            .expect("a setting in the current module");
        if matches!(meta.kind, crate::tui::meta::SettingKind::Bool) {
            let on = crate::config::is_truthy(app.settings.get(meta.key));
            app.settings.set(meta.key, if on { "0" } else { "1" });
        } else {
            app.settings.set(meta.key, "dirty-value");
        }
        let text = frame_text(&mut app, 140, 40);
        assert!(text.contains("●1"), "dirty count missing: {text}");
    }

    #[test]
    fn dashboard_swap_meter_is_bracketed_and_zero_is_visible_track() {
        use ratatui::style::Style;
        let zero_utf8: String = crate::tui::widgets::meter_spans(
            0.0,
            12,
            true,
            Style::default().fg(crate::tui::theme::OK),
        )
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        assert_eq!(zero_utf8, "[············]");
        assert!(!zero_utf8.contains("0%"));
        let zero_ascii: String = crate::tui::widgets::meter_spans(
            0.0,
            12,
            false,
            Style::default().fg(crate::tui::theme::OK),
        )
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        assert_eq!(zero_ascii, "[............]");
        let tiny: String = crate::tui::widgets::meter_spans(
            0.01,
            12,
            true,
            Style::default().fg(crate::tui::theme::OK),
        )
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        assert_eq!(tiny.matches('█').count(), 1, "{tiny}");

        let mut app = test_app();
        app.system_state.dashboard_rx = None;
        app.system_state.dashboard = Some(crate::tui::views::system::SystemDashboard {
            os: "Ubuntu 24.04".into(),
            family: "debian".into(),
            pkg_mgr: "apt".into(),
            kernel: "6.8.0".into(),
            arch: "x86_64".into(),
            cpu: "Test CPU".into(),
            cores: 4,
            virt: "kvm".into(),
            hostname: "srv".into(),
            uptime: "1h 0m".into(),
            load: "0.1 / 0.1 / 0.1".into(),
            timezone: "UTC".into(),
            ntp: "synchronized".into(),
            swap_detail: "none".into(),
            primary_ip: "192.0.2.10".into(),
            firewall_active: true,
            firewall_backend: "ufw".into(),
            firewall_rules_count: 3,
            ssh_port: "22".into(),
            ssh_password_auth: "no".into(),
            ssh_root_login: "no".into(),
            fail2ban_state: "active".into(),
            mac_kind: crate::mac::MacKind::SeLinux,
            mac_state: "Enforcing (targeted)".into(),
            mac_enforcing: true,
            failed_units: 0,
            reboot_required: false,
        });
        // Wide overview: the Resources card's swap gauge is a framed meter.
        let rows = frame_lines(&mut app, 140, 40);
        let swap_title = rows
            .iter()
            .position(|r| r.contains("Swap / ZRAM"))
            .expect("swap gauge title");
        let swap_bar = rows.get(swap_title + 1).expect("swap gauge row").clone();
        assert!(
            swap_bar.contains('[') && swap_bar.contains(']'),
            "swap gauge is not bracketed: {swap_bar}"
        );
        assert!(
            swap_bar.contains('█') || swap_bar.contains('·'),
            "swap gauge has no visible fill/track: {swap_bar}"
        );
        // Narrow overview: the Swap row always carries the bracketed meter.
        let rows = frame_lines(&mut app, 78, 34);
        let swap_row = rows
            .iter()
            .find(|r| r.contains("Swap") && r.contains('[') && r.contains(']'))
            .unwrap_or_else(|| panic!("bracketed Swap row missing: {}", rows.join("\n")));
        assert!(
            swap_row.contains('█') || swap_row.contains('·'),
            "swap row has no visible meter cells: {swap_row}"
        );
        if !cfg_swap_configured(&mut app) {
            assert!(
                !swap_row.contains("(0%)"),
                "0% swap must render a visible bracketed track, not a floating 0%: {swap_row}"
            );
        }
    }

    fn cfg_swap_configured(app: &mut App) -> bool {
        let _ = app;
        crate::sys::metrics::snapshot().swap_configured()
    }

    #[test]
    fn select_or_custom_and_choice_pick_presets_or_open_prefilled_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        let meta = crate::tui::meta::setting_meta_by_key("timezone").expect("timezone meta");
        let options = match meta.kind {
            crate::tui::meta::SettingKind::SelectOrCustom(options) => options,
            other => panic!("timezone must be SelectOrCustom, got {other:?}"),
        };
        assert!(!options.is_empty());
        // Preset selection applies immediately and closes the picker.
        app.overlay = Some(app::Overlay::Select(app::SelectModal {
            title: "Timezone".into(),
            meta,
            selected: 1,
            scroll: 0,
        }));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert_eq!(app.settings.get("timezone"), options[1].value);

        // `+ Custom value…` transitions to a prefilled InputModal.
        app.settings.set("timezone", "UTC");
        app.overlay = Some(app::Overlay::Select(app::SelectModal {
            title: "Timezone".into(),
            meta,
            selected: options.len(),
            scroll: 0,
        }));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert_eq!(modal.key, "timezone");
                assert_eq!(modal.value(), "UTC");
            }
            other => panic!("expected custom InputModal, got {other:?}"),
        }

        // Live-menu ChoiceModal: preset commit routes through the Input
        // dispatcher and custom opens a prefilled InputModal.
        app.settings.set("hostname", "srv");
        let choice = |selected: usize| app::ChoiceModal {
            title: "Hostname choice".into(),
            prompt: "Pick a hostname".into(),
            options: vec![
                ("web-1".into(), "web-1".into(), "Use web-1".into()),
                ("web-2".into(), "web-2".into(), "Use web-2".into()),
            ],
            allow_custom: true,
            custom_input: Some(app::InputModal {
                title: "Hostname choice".into(),
                prompt: "Pick a hostname".into(),
                input: crate::tui::widgets::input::TextInput::new("srv"),
                masked: false,
                multiline: false,
                key: "hostname".into(),
                env: None,
                default: None,
                hint: None,
            }),
            selected,
            scroll: 0,
            target_key: "hostname".into(),
        };
        app.overlay = Some(app::Overlay::Choice(choice(0)));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert_eq!(app.settings.get("hostname"), "web-1");

        app.overlay = Some(app::Overlay::Choice(choice(2)));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert_eq!(modal.key, "hostname");
                assert_eq!(modal.value(), "srv");
            }
            other => panic!("expected custom choice InputModal, got {other:?}"),
        }
        // Typing a custom value commits through the same path.
        if let Some(app::Overlay::Input(modal)) = app.overlay.as_mut() {
            modal.input.clear();
            for ch in "edge-9".chars() {
                modal.input.insert_char(ch);
            }
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert_eq!(app.settings.get("hostname"), "edge-9");
    }

    #[test]
    fn ssh_config_error_message_uses_semantic_error_color() {
        let mut app = test_app();
        app.switch_section(app::Section::Ssh);
        app.ssh_sub = 0;
        app.ssh_view.rx = None;
        let load = crate::sshcfg::SshConfigLoad {
            config: crate::sshcfg::SshConfig::default(),
            effective: true,
            penalty_supported: true,
            active: true,
            ssh_client: None,
            guard_active: false,
            has_authorized_keys: true,
        };
        app.ssh_view.draft = load.config.clone();
        app.ssh_view.loaded = load.config.clone();
        app.ssh_view.load = Some(load);
        app.ssh_view.message = Some("Apply failed: permission denied".into());
        let (buffer, text) = frame_cells(&mut app, 120, 32);
        assert!(text.contains("Apply failed: permission denied"), "{text}");
        assert_eq!(
            fg_at(&buffer, &text, "Apply failed: permission denied"),
            crate::tui::theme::ERR
        );
    }

    #[test]
    fn help_overlay_documents_fail2ban_ignore_ssh_ip_key() {
        let mut app = test_app();
        app.overlay = Some(app::Overlay::Help(app::HelpModal::default()));
        let text = frame_text(&mut app, 160, 160);
        assert!(text.contains("g ignore SSH IP"), "{text}");
    }

    #[test]
    fn wg_peer_wizard_marks_allowed_ips_required() {
        let mut app = test_app();
        app.overlay = Some(app::Overlay::WgPeerWizard(app::WgPeerWizardModal::default()));
        let rows = frame_lines(&mut app, 140, 36);
        let text = rows.join("\n");
        let normalized = text
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let allowed = rows
            .iter()
            .find(|row| row.contains("AllowedIPs"))
            .unwrap_or_else(|| panic!("AllowedIPs row missing: {text}"));
        assert!(allowed.contains("required"), "{allowed}");
        assert!(allowed.contains("10.8.0.2/32"), "{allowed}");
        let keepalive = rows
            .iter()
            .find(|row| row.contains("PersistentKeepalive"))
            .unwrap_or_else(|| panic!("PersistentKeepalive row missing: {text}"));
        assert!(keepalive.contains("25"), "{keepalive}");
        assert!(
            normalized.contains("(optional — press p to generate a PSK)"),
            "{text}"
        );
        assert!(
            normalized.contains("(required — press g to generate a client keypair)"),
            "{text}"
        );
    }

    #[test]
    fn wg_client_config_never_leaks_another_peers_private_key() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let own_pub = wg_test_key('P');
        let other_pub = wg_test_key('Q');
        let own_priv = wg_test_key('L');
        let other_priv = wg_test_key('M');
        let mut cfg = wg_test_iface("wg0", &wg_test_key('S'), &wg_test_key('X'));
        cfg.peers = vec![
            crate::vpn::WgPeerConfig {
                name: "laptop".into(),
                public_key: own_pub.clone(),
                allowed_ips: "10.8.0.2/32".into(),
                endpoint: "vpn.example.com:51820".into(),
                persistent_keepalive: "25".into(),
                ..Default::default()
            },
            crate::vpn::WgPeerConfig {
                name: "phone".into(),
                public_key: other_pub.clone(),
                allowed_ips: "10.8.0.3/32".into(),
                endpoint: "vpn.example.com:51820".into(),
                persistent_keepalive: "25".into(),
                ..Default::default()
            },
        ];
        let mut app = test_app();
        app.switch_section(app::Section::Vpn);
        app.vpn.rx = None;
        app.vpn.action_rx = None;
        app.vpn.snapshot = Some(wg_test_snapshot(true, vec![cfg], Vec::new()));
        app.set_active_sub(1);
        app.vpn.generated_client_privkey = Some((other_pub.clone(), other_priv.clone()));

        // Selected peer is the first (laptop): the stored key belongs to phone
        // and must never be rendered into laptop's config.
        app.vpn.selected_peer = 0;
        app.vpn.last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        let body = match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => modal.lines.join("\n"),
            other => panic!("expected client config modal, got {other:?}"),
        };
        assert!(
            body.contains("PrivateKey = <INSERT_CLIENT_PRIVATE_KEY>"),
            "{body}"
        );
        assert!(
            !body.contains(&other_priv),
            "foreign privkey leaked: {body}"
        );
        assert!(
            !body.contains(&own_priv),
            "unrelated privkey leaked: {body}"
        );
        app.overlay = None;

        // Selecting the matching peer uses its stored private key.
        app.vpn.selected_peer = 1;
        app.vpn.last_selected = None;
        app.vpn.generated_client_privkey = Some((other_pub.clone(), other_priv.clone()));
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        let body = match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => modal.lines.join("\n"),
            other => panic!("expected client config modal, got {other:?}"),
        };
        assert!(
            body.contains(&format!("PrivateKey = {}", other_priv)),
            "{body}"
        );
        assert!(!body.contains(&own_priv), "{body}");
    }

    fn wg_test_key(ch: char) -> String {
        format!("{}{}=", ch, ch.to_string().repeat(42))
    }

    fn wg_test_snapshot(
        installed: bool,
        configs: Vec<crate::vpn::WgInterfaceConfig>,
        wg: Vec<crate::vpn::WgInterface>,
    ) -> crate::vpn::VpnSnapshot {
        crate::vpn::VpnSnapshot {
            wg_installed: installed,
            configs,
            wg,
            ..Default::default()
        }
    }

    fn wg_test_iface(
        name: &str,
        private_key: &str,
        peer_psk: &str,
    ) -> crate::vpn::WgInterfaceConfig {
        crate::vpn::WgInterfaceConfig {
            name: name.into(),
            address: "10.8.0.1/24".into(),
            listen_port: "51820".into(),
            private_key: private_key.into(),
            public_key: wg_test_key('I'),
            dns: "1.1.1.1".into(),
            peers: vec![crate::vpn::WgPeerConfig {
                name: "laptop".into(),
                public_key: wg_test_key('P'),
                preshared_key: peer_psk.into(),
                allowed_ips: "10.8.0.2/32".into(),
                endpoint: "vpn.example.com:51820".into(),
                persistent_keepalive: "25".into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn vpn_three_tabs_cycle_and_install_overlay_is_tab_scoped() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Vpn);
        app.vpn.rx = None;
        app.vpn.snapshot = Some(wg_test_snapshot(false, Vec::new(), Vec::new()));
        app.nav_focus = app::NavFocus::Content;
        app.set_active_sub(0);
        assert_eq!(app.vpn_sub, 0);
        for expected in [1usize, 2, 0] {
            app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert_eq!(app.vpn_sub, expected);
        }

        app.overlay = None;
        app.set_active_sub(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.action, app::ConfirmAction::WireguardInstall)
            }
            other => panic!("expected WireGuard install overlay, got {other:?}"),
        }
        app.overlay = None;
        app.set_active_sub(1);
        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.action, app::ConfirmAction::WireguardInstall)
            }
            other => panic!("expected WireGuard install overlay on peers tab, got {other:?}"),
        }
        app.overlay = None;
        app.set_active_sub(2);
        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);

        app.vpn.snapshot = Some(wg_test_snapshot(true, Vec::new(), Vec::new()));
        app.set_active_sub(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
    }

    #[test]
    fn vpn_view_redacted_and_client_config_modals_are_scrollable_noops() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let private_key = wg_test_key('S');
        let psk = wg_test_key('X');
        let mut cfg = wg_test_iface("wg0", &private_key, &psk);
        for idx in 0..12 {
            let mut peer = cfg.peers[0].clone();
            peer.name = format!("peer-{idx}");
            peer.public_key = format!("PEER{:0>39}=", idx);
            cfg.peers.push(peer);
        }
        let mut app = test_app();
        app.switch_section(app::Section::Vpn);
        app.vpn.rx = None;
        app.vpn.action_rx = None;
        app.vpn.snapshot = Some(wg_test_snapshot(true, vec![cfg], Vec::new()));
        app.set_active_sub(0);
        let text = frame_text(&mut app, 130, 30);
        assert!(text.contains("[v] View"), "{text}");

        app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert_eq!(modal.title, "WireGuard wg0 (redacted)");
                assert_eq!(modal.action, app::ConfirmAction::Noop);
                assert!(modal.lines.iter().any(|line| line.contains("<redacted>")));
                assert!(!modal.lines.iter().any(|line| line.contains(&private_key)));
                assert!(!modal.lines.iter().any(|line| line.contains(&psk)));
            }
            other => panic!("expected redacted view modal, got {other:?}"),
        }
        let text = frame_text(&mut app, 130, 20);
        assert!(text.contains("WireGuard wg0 (redacted)"), "{text}");
        assert!(text.contains("<redacted>"), "{text}");
        assert!(!text.contains(&private_key), "{text}");
        assert!(!text.contains(&psk), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => assert_eq!(modal.scroll, 1),
            other => panic!("expected redacted view modal, got {other:?}"),
        }
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => assert!(modal.scroll > 1),
            other => panic!("expected redacted view modal, got {other:?}"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);

        app.set_active_sub(1);
        app.vpn.selected_peer = 0;
        app.vpn.last_selected = None;
        app.vpn.generated_client_privkey = None;
        let text = frame_text(&mut app, 130, 30);
        assert!(text.contains("[c] Client cfg"), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(
                    modal.title.starts_with("WireGuard client config — "),
                    "{}",
                    modal.title
                );
                assert_eq!(modal.action, app::ConfirmAction::Noop);
                let body = modal.lines.join("\n");
                assert!(body.contains("[Interface]"), "{body}");
                assert!(
                    body.contains("PrivateKey = <INSERT_CLIENT_PRIVATE_KEY>"),
                    "{body}"
                );
                assert!(body.contains("Endpoint = <SERVER_IP>:51820"), "{body}");
                assert!(
                    body.contains(&format!("PublicKey = {}", wg_test_key('I'))),
                    "{body}"
                );
            }
            other => panic!("expected client config modal, got {other:?}"),
        }
        let text = frame_text(&mut app, 130, 30);
        assert!(text.contains("WireGuard client config"), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
    }

    #[test]
    fn vpn_interface_and_peer_wizards_validate_and_save() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Vpn);
        app.vpn.rx = None;
        app.vpn.action_rx = None;
        app.vpn.snapshot = Some(wg_test_snapshot(
            true,
            vec![
                wg_test_iface("wg0", &wg_test_key('S'), &wg_test_key('X')),
                wg_test_iface("wg1", &wg_test_key('T'), &wg_test_key('Y')),
            ],
            Vec::new(),
        ));
        app.set_active_sub(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        let text = frame_text(&mut app, 130, 34);
        assert!(text.contains("New WireGuard Interface"), "{text}");
        assert!(text.contains("PrivateKey"), "{text}");

        app.handle_hit(crate::tui::hitmap::HitAction::WgIfaceWizardRow(11));
        match &app.overlay {
            Some(app::Overlay::WgInterfaceWizard(modal)) => {
                assert!(modal.save_config);
                assert_eq!(modal.selected, 11);
            }
            other => panic!("expected interface wizard, got {other:?}"),
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgIfaceWizardRow(12));
        match &app.overlay {
            Some(app::Overlay::WgInterfaceWizard(modal)) => {
                assert!(!modal.enable_start);
                assert_eq!(modal.selected, 12);
            }
            other => panic!("expected interface wizard, got {other:?}"),
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgIfaceWizardRow(1));
        match &app.overlay {
            Some(app::Overlay::WgInterfaceWizard(modal)) => {
                assert_eq!(modal.selected, 1);
                assert!(modal.editing.is_some());
            }
            other => panic!("expected interface wizard, got {other:?}"),
        }
        if let Some(app::Overlay::WgInterfaceWizard(modal)) = app.overlay.as_mut() {
            modal.editing = None;
            modal.address = "not-an-address".into();
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgIfaceWizardSave);
        match &app.overlay {
            Some(app::Overlay::WgInterfaceWizard(modal)) => {
                assert!(
                    modal
                        .error
                        .as_deref()
                        .map(|e| e.contains("Address"))
                        .unwrap_or(false),
                    "{:?}",
                    modal.error
                );
            }
            other => panic!("invalid interface should keep modal open, got {other:?}"),
        }
        if let Some(app::Overlay::WgInterfaceWizard(modal)) = app.overlay.as_mut() {
            modal.address = "10.8.0.1/24".into();
            modal.private_key = wg_test_key('K');
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgIfaceWizardSave);
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert!(app.vpn.action_rx.is_some());
        app.vpn.action_rx = None;

        app.set_active_sub(1);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        let text = frame_text(&mut app, 130, 34);
        assert!(text.contains("Add WireGuard Peer"), "{text}");
        match &app.overlay {
            Some(app::Overlay::WgPeerWizard(modal)) => {
                assert_eq!(modal.interface(), "wg0");
                assert_eq!(modal.interfaces, vec!["wg0".to_string(), "wg1".into()]);
            }
            other => panic!("expected peer wizard, got {other:?}"),
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgPeerWizardRow(0));
        match &app.overlay {
            Some(app::Overlay::WgPeerWizard(modal)) => assert_eq!(modal.interface(), "wg1"),
            other => panic!("expected peer wizard, got {other:?}"),
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgPeerWizardRow(1));
        match &app.overlay {
            Some(app::Overlay::WgPeerWizard(modal)) => {
                assert_eq!(modal.selected, 1);
                assert!(modal.editing.is_some());
            }
            other => panic!("expected peer wizard, got {other:?}"),
        }
        if let Some(app::Overlay::WgPeerWizard(modal)) = app.overlay.as_mut() {
            modal.editing = None;
            modal.public_key = "bad".into();
            modal.allowed_ips = "10.8.0.2/32".into();
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgPeerWizardSave);
        match &app.overlay {
            Some(app::Overlay::WgPeerWizard(modal)) => {
                assert!(
                    modal
                        .error
                        .as_deref()
                        .map(|e| e.contains("public key"))
                        .unwrap_or(false),
                    "{:?}",
                    modal.error
                );
            }
            other => panic!("invalid peer should keep modal open, got {other:?}"),
        }
        if let Some(app::Overlay::WgPeerWizard(modal)) = app.overlay.as_mut() {
            modal.public_key = wg_test_key('Q');
        }
        app.handle_hit(crate::tui::hitmap::HitAction::WgPeerWizardSave);
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
        assert!(app.vpn.action_rx.is_some());
    }

    #[test]
    fn fail2ban_config_row_click_preserves_edits() {
        let mut app = test_app();
        app.switch_section(app::Section::Fail2ban);
        app.fail2ban.rx = None;
        app.fail2ban_sub = 0;
        app.fail2ban.config = crate::fail2ban::Fail2banConfig {
            backend: "custom-backend".into(),
            banaction: "custom-action".into(),
            bantime: "1h".into(),
            findtime: "10m".into(),
            maxretry: "9".into(),
            ignoreip: "203.0.113.9".into(),
        };
        app.handle_hit(crate::tui::hitmap::HitAction::Fail2banConfigRow(4));
        assert_eq!(app.fail2ban_sub, 1);
        assert_eq!(app.fail2ban.config_selected, 4);
        assert_eq!(app.fail2ban.focus, app::Fail2banFocus::Jails);
        assert_eq!(app.fail2ban.config.backend, "custom-backend");
        assert_eq!(app.fail2ban.config.maxretry, "9");
        assert_eq!(app.fail2ban.config.ignoreip, "203.0.113.9");
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("custom-backend"), "{text}");
        assert!(text.contains("203.0.113.9"), "{text}");
        assert!(text.contains("[g] Ignore SSH IP"), "{text}");
        assert!(!text.contains("[i] Ignore SSH IP"), "{text}");
    }

    #[test]
    fn packages_curated_key_is_scoped_to_updates_and_installed_tabs() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        for sub in [0usize, 1] {
            app.packages_sub = sub;
            app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
            match &app.overlay {
                Some(app::Overlay::Packages(modal)) => {
                    assert!(modal.install_on_confirm, "sub {sub}")
                }
                other => panic!("sub {sub}: expected packages overlay, got {other:?}"),
            }
            app.overlay = None;
        }
        app.packages_sub = 2;
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);
    }

    #[test]
    fn containers_runtime_action_bar_selection_hitbox_and_scroll() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers.rx = None;
        app.containers_sub = 3;
        app.containers.runtime_rx = None;
        app.containers.action_rx = None;
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
            docker: crate::containers::ContainerRuntime {
                name: "Docker".into(),
                installed: true,
                version: "Docker version 27.3.1".into(),
                service: "active".into(),
                settings: vec![("Log driver".into(), "json-file".into())],
            },
            podman: crate::containers::ContainerRuntime {
                name: "Podman".into(),
                ..Default::default()
            },
            rootless_users: Vec::new(),
            compose: vec![("docker compose".into(), "2.29.7".into())],
            network: vec![(
                "Docker registry mirrors".into(),
                "https://mirror.example.com".into(),
            )],
            disk: vec!["Images  12  4  1.2GB  800MB".into()],
        });
        app.containers.runtime_selected = 0;
        app.containers.runtime_scroll = 0;
        let lines = frame_lines(&mut app, 130, 30);
        let text = lines.join("\n");
        for needle in [
            "[Enter] Edit",
            "[a] Apply",
            "[r] Refresh",
            "Editable settings",
            "Podman config scope",
            "Registry mirror",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        let y = lines
            .iter()
            .position(|line| line.contains("Registry mirror ──"))
            .unwrap_or_else(|| panic!("registry mirror row missing: {text}"));
        let x = char_pos(&lines[y], "Registry");
        assert_eq!(
            app.hitmap.hit(x as u16, y as u16),
            Some(&crate::tui::hitmap::HitAction::RuntimeSettingRow(1))
        );

        app.handle_hit(crate::tui::hitmap::HitAction::RuntimeSettingRow(5));
        assert_eq!(app.containers.runtime_selected, 5);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_selected, 4);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_selected, 5);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_selected, 6);

        app.containers.runtime_scroll = 0;
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_scroll, 10);
        let _ = frame_text(&mut app, 130, 18);
        let max = app
            .scroll_max
            .get(&crate::tui::hitmap::ScrollArea::ContainersRuntime)
            .copied()
            .unwrap_or(0);
        assert!(
            app.containers.runtime_scroll <= max,
            "scroll {} exceeds max {}",
            app.containers.runtime_scroll,
            max
        );
    }
    #[test]
    fn toast_expiry_and_tagged_refresh_completion_lifecycle() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::time::{Duration, Instant};
        let mut app = test_app();
        app.switch_section(app::Section::Interfaces);
        app.interfaces_sub = 1;

        // Direct expiry clears the live toast on the next background poll.
        app.set_status("expired toast", app::StatusKind::Info);
        if let Some(msg) = app.status.as_mut() {
            msg.expires_at = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
        }
        app.poll_background();
        assert!(app.status.is_none(), "{:?}", app.status);

        // Busy tagged refresh replaces the toast with "already in progress";
        // the receiver completing turns that same tag into "Refreshed".
        let (tx, rx) = std::sync::mpsc::channel::<Vec<crate::netcfg::RouteRow>>();
        app.network.routes_rx = Some(rx);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(
            app.status.as_ref().map(|s| s.text.as_str()),
            Some("Refresh already in progress…")
        );
        tx.send(Vec::new()).unwrap();
        app.poll_background();
        let done = app.status.as_ref().expect("refreshed toast");
        assert_eq!(done.text, "Refreshed");
        assert_eq!(done.kind, app::StatusKind::Ok);
        assert_eq!(done.tag, Some("routes"));

        // A disconnected receiver clears the matching tagged toast.
        let (tx2, rx2) = std::sync::mpsc::channel::<Vec<crate::netcfg::RouteRow>>();
        app.network.routes_rx = Some(rx2);
        app.set_status_tagged(
            "Refresh already in progress…",
            app::StatusKind::Info,
            "routes",
        );
        drop(tx2);
        app.poll_background();
        assert!(app.status.is_none(), "{:?}", app.status);

        // Silent background loads with no matching tag never emit a toast.
        app.status = None;
        let (tx3, rx3) = std::sync::mpsc::channel::<Vec<crate::netcfg::RouteRow>>();
        app.network.routes_rx = Some(rx3);
        tx3.send(Vec::new()).unwrap();
        app.poll_background();
        assert!(app.status.is_none(), "{:?}", app.status);
    }

    #[test]
    fn proxy_unified_row_navigation_and_activation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Proxy);
        app.settings.proxy_enabled = "0".into();
        app.settings.proxy_url = "http://user:supersecret@10.0.0.9:8080".into();
        app.proxy_view.detected = "http://user:detectedsecret@10.0.0.1:3128".into();
        app.proxy_view.selected = 0;
        app.proxy_view.last_selected = None;

        let text = frame_text(&mut app, 120, 32);
        assert!(text.contains("OFF"), "{text}");
        assert!(!text.contains("supersecret"), "{text}");
        assert!(!text.contains("detectedsecret"), "{text}");
        assert!(!text.contains("ON ("), "{text}");
        for needle in [
            "[Enter] Edit/Toggle",
            "[o] Apply ON",
            "[f] Remove OFF",
            "[r] Refresh",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }

        // Row navigation covers all nine rows with arrows and j/k.
        for _ in 0..8 {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        assert_eq!(app.proxy_view.selected, 8);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.proxy_view.selected, 7);
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.proxy_view.selected, 6);
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(app.proxy_view.selected, 0);
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.proxy_view.selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(app.proxy_view.selected, 8);

        // Status row toggles proxy ON/OFF.
        app.proxy_view.selected = 0;
        app.settings.proxy_enabled = "0".into();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.settings.proxy_enabled, "1");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.settings.proxy_enabled, "0");

        // Proxy URL row opens a masked input modal.
        app.proxy_view.selected = 1;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert!(modal.masked);
                assert_eq!(modal.key, "proxy_url");
            }
            other => panic!("expected masked proxy URL input, got {other:?}"),
        }
        app.overlay = None;

        // Scope Enter opens the persistent/session choice modal; Space toggles.
        app.proxy_view.selected = 2;
        app.settings.proxy_scope = "persistent".into();
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.settings.proxy_scope, "session");
        assert!(app.overlay.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "proxy_scope");
                assert!(!modal.allow_custom);
                assert_eq!(modal.options.len(), 2);
            }
            other => panic!("expected proxy scope choice, got {other:?}"),
        }
        app.overlay = None;

        // no_proxy row opens its input modal.
        app.proxy_view.selected = 3;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => assert_eq!(modal.key, "no_proxy"),
            other => panic!("expected no_proxy input, got {other:?}"),
        }
        app.overlay = None;

        // Target rows 4..=8 toggle their checkboxes.
        for (offset, (key, _, _)) in app::PROXY_TARGET_KEYS.iter().enumerate() {
            app.settings.set(key, "0");
            app.proxy_view.selected = 4 + offset;
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert_eq!(app.settings.get(key), "1", "{key}");
            app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
            assert_eq!(app.settings.get(key), "0", "{key}");
        }

        // OFF plus a detected URL renders the sanitized detected URL muted.
        app.settings.proxy_enabled = "0".into();
        app.settings.proxy_url.clear();
        app.proxy_view.detected = "http://user:detectedsecret@10.0.0.1:3128".into();
        let text = frame_text(&mut app, 120, 32);
        assert!(text.contains("detected: http://10.0.0.1:3128"), "{text}");
        assert!(!text.contains("detectedsecret"), "{text}");
        assert!(!text.contains("ON ("), "{text}");
    }

    #[test]
    fn kernel_limits_unified_rows_activate_bbr_tuned_journald_and_nofile() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let limits = |tuned: &str, bbr: bool| crate::kernel::LimitsSnapshot {
            tuned: tuned.into(),
            bbr_active: bbr,
            osrelease: "6.8.0-test".into(),
            cmdline: "quiet".into(),
            limits: vec![("* soft nofile".into(), "65535".into())],
            ..Default::default()
        };
        let mut app = test_app();
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 2;
        app.kernel.limits = Some(limits(
            "Current active profile: throughput-performance",
            false,
        ));
        app.kernel.limits_selected = 0;
        app.kernel.limits_last_selected = None;

        let text = frame_text(&mut app, 120, 32);
        assert!(text.contains("throughput-performance"), "{text}");
        assert!(!text.contains("Current active profile:"), "{text}");
        assert!(text.contains("[Enter] Edit/Toggle"), "{text}");
        assert!(!text.contains("[I] Install tuned"), "{text}");
        assert!(text.contains("[r] Refresh"), "{text}");

        // Arrow and j/k selection on the four rows.
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.kernel.limits_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.kernel.limits_selected, 2);
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.kernel.limits_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.kernel.limits_selected, 0);

        // Row 0 toggles BBR (off -> on).
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.kernel.action_rx.is_some());
        assert_eq!(app.kernel.message.as_deref(), Some("Running kernel action"));

        // Row 1 opens tuned choice with the active profile pre-selected,
        // stripping the "Current active profile:" prefix.
        app.overlay = None;
        app.kernel.limits_selected = 1;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "kernel-tuned-profile");
                assert_eq!(modal.options[modal.selected].0, "throughput-performance");
                assert_eq!(
                    modal.custom_input.as_ref().map(|i| i.value().to_string()),
                    Some("throughput-performance".into())
                );
                assert!(modal.options.iter().all(|(_, l, d)| {
                    !l.contains("Current active profile") && !d.contains("Current active profile")
                }));
            }
            other => panic!("expected tuned profile choice, got {other:?}"),
        }
        app.overlay = None;

        // Row 2 opens Journald choice; row 3 opens NOFILE choice.
        app.kernel.limits_selected = 2;
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "kernel-journald");
            }
            other => panic!("expected journald choice, got {other:?}"),
        }
        app.overlay = None;
        app.kernel.limits_selected = 3;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "kernel-nofile");
            }
            other => panic!("expected nofile choice, got {other:?}"),
        }
        app.overlay = None;

        // A missing tuned installation opens the install confirmation from row 1.
        app.kernel.limits = Some(limits("tuned-adm not installed", false));
        app.kernel.limits_selected = 1;
        app.kernel.limits_last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(matches!(modal.action, app::ConfirmAction::TunedInstall));
            }
            other => panic!("expected tuned install confirmation, got {other:?}"),
        }
    }

    #[test]
    fn kernel_sysctl_table_presets_prompt_and_conflict_detail_render_cleanly() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 0;
        app.kernel.sysctl_loaded = true;
        app.kernel.sysctl_active_tuned = "throughput-performance".into();
        app.kernel.sysctl_tuned_count = 2;
        app.kernel.sysctl = vec![
            crate::kernel::SysctlRow {
                key: "vm.swappiness".into(),
                value: "10".into(),
                persisted: "60".into(),
                default_val: "60".into(),
                recommended: "10".into(),
                desc: "Kernel tendency to swap anonymous pages; lower keeps memory resident".into(),
                tuned_owner: String::new(),
            },
            crate::kernel::SysctlRow {
                key: "net.core.somaxconn".into(),
                value: "4096".into(),
                persisted: "4096".into(),
                default_val: "4096".into(),
                recommended: "4096".into(),
                desc: "Maximum listen backlog for pending socket connections".into(),
                tuned_owner: "throughput-performance".into(),
            },
        ];
        app.kernel.sysctl_selected = 1;
        app.kernel.sysctl_last_selected = None;
        let lines = frame_lines(&mut app, 130, 32);
        let text = lines.join("\n");
        let header = lines
            .iter()
            .position(|line| {
                line.contains("KEY")
                    && line.contains("LIVE")
                    && line.contains("PERSISTED")
                    && line.contains("REC")
                    && line.contains("OWNER")
            })
            .unwrap_or_else(|| panic!("missing sysctl table header: {text}"));
        assert!(lines[header + 1].contains('─'), "{text}");
        assert!(
            text.contains("Drop-in: /etc/sysctl.d/99-temper-kernel.conf"),
            "{text}"
        );
        assert!(
            text.contains("tuned: throughput-performance (2 sysctl keys)"),
            "{text}"
        );
        assert!(text.contains("Conflict:"), "{text}");
        assert!(text.contains("throughput-performance"), "{text}");
        assert!(text.contains("[P] Presets"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // [P] opens the curated preset chooser built from SYSCTL_PRESETS.
        app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "sysctl-preset");
                assert_eq!(modal.options.len(), crate::kernel::SYSCTL_PRESETS.len());
                assert!(!modal.allow_custom);
                assert_eq!(modal.options[0].1, "Web server");
                assert!(modal.options[0].2.contains("net.core.somaxconn=4096"));
            }
            other => panic!("expected sysctl preset choice, got {other:?}"),
        }
        app.overlay = None;

        // Enter on a key opens a contextual prompt with metadata and conflict note.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert_eq!(modal.key, "sysctl-edit:net.core.somaxconn");
                assert!(
                    modal.prompt.contains("Maximum listen backlog"),
                    "{}",
                    modal.prompt
                );
                assert!(modal.prompt.contains("default: 4096"), "{}", modal.prompt);
                assert!(
                    modal.prompt.contains("recommended: 4096"),
                    "{}",
                    modal.prompt
                );
                assert!(
                    modal.prompt.contains("tuned owner: throughput-performance"),
                    "{}",
                    modal.prompt
                );
                assert!(
                    modal.prompt.contains("conflict: tuned also sets this key"),
                    "{}",
                    modal.prompt
                );
                assert!(
                    modal.prompt.ends_with(" -> 99-temper-kernel.conf"),
                    "{}",
                    modal.prompt
                );
                assert!(
                    !modal.prompt.contains("New value (applied live"),
                    "{}",
                    modal.prompt
                );
            }
            other => panic!("expected sysctl input modal, got {other:?}"),
        }
        app.overlay = None;

        // Without a description the prompt keeps the explicit verbose help text.
        app.kernel.sysctl[1].desc.clear();
        app.kernel.sysctl_selected = 1;
        app.kernel.sysctl_last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Input(modal)) => {
                assert!(
                    modal
                        .prompt
                        .ends_with("New value (applied live with sysctl -w and persisted)."),
                    "{}",
                    modal.prompt
                );
                assert!(
                    !modal.prompt.contains(" -> 99-temper-kernel.conf"),
                    "{}",
                    modal.prompt
                );
            }
            other => panic!("expected sysctl input modal, got {other:?}"),
        }
    }

    #[test]
    fn kernel_sysctl_strip_colors_dividers_and_owner_cells_are_semantic() {
        let mut app = test_app();
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 0;
        app.kernel.sysctl_loaded = true;
        app.kernel.sysctl_active_tuned = "throughput-performance".into();
        app.kernel.sysctl_tuned_count = 2;
        app.kernel.sysctl = vec![
            crate::kernel::SysctlRow {
                key: "vm.swappiness".into(),
                value: "10".into(),
                persisted: "60".into(),
                default_val: "60".into(),
                recommended: "10".into(),
                desc: "Conflict key".into(),
                tuned_owner: "balanced".into(),
            },
            crate::kernel::SysctlRow {
                key: "net.core.somaxconn".into(),
                value: "4096".into(),
                persisted: String::new(),
                default_val: "4096".into(),
                recommended: "4096".into(),
                desc: "Tuned-only key".into(),
                tuned_owner: "balanced".into(),
            },
            crate::kernel::SysctlRow {
                key: "net.ipv4.ip_forward".into(),
                value: "1".into(),
                persisted: "1".into(),
                default_val: "0".into(),
                recommended: "1".into(),
                desc: "Temper key".into(),
                tuned_owner: String::new(),
            },
            crate::kernel::SysctlRow {
                key: "fs.file-max".into(),
                value: "10".into(),
                persisted: String::new(),
                default_val: "10".into(),
                recommended: String::new(),
                desc: "Kernel default key".into(),
                tuned_owner: String::new(),
            },
            crate::kernel::SysctlRow {
                key: "dummy.key".into(),
                value: "1".into(),
                persisted: String::new(),
                default_val: String::new(),
                recommended: String::new(),
                desc: "Dummy detail for divider".into(),
                tuned_owner: String::new(),
            },
        ];
        // Select the trailing row so the semantic rows keep their own cell colors.
        app.kernel.sysctl_selected = 4;
        app.kernel.sysctl_last_selected = None;
        app.kernel.sysctl_scroll = 0;

        let lines = frame_lines(&mut app, 130, 34);
        let text = lines.join("\n");
        let status_y = lines
            .iter()
            .position(|l| l.contains("Drop-in: /etc/sysctl.d/99-temper-kernel.conf"))
            .unwrap();
        assert!(lines[status_y + 1].contains('─'), "{text}");
        assert!(
            lines[status_y].contains("tuned: throughput-performance (2 sysctl keys)"),
            "{text}"
        );
        let header_y = lines
            .iter()
            .position(|l| l.contains("OWNER") && l.contains("PERSISTED"))
            .unwrap();
        assert!(lines[header_y + 1].contains('─'), "{text}");
        let detail_y = lines
            .iter()
            .position(|l| l.contains("Dummy detail for divider"))
            .unwrap();
        assert!(detail_y > 0 && lines[detail_y - 1].contains('─'), "{text}");
        assert!(text.contains("tuned:balanced"), "{text}");
        assert!(text.contains("temper"), "{text}");
        assert!(text.contains("kernel"), "{text}");
        assert!(!text.contains('…'), "{text}");

        let (buffer, text) = frame_cells(&mut app, 130, 34);
        use crate::tui::theme;
        assert_eq!(fg_at(&buffer, &text, "Drop-in:"), theme::MUTED);
        assert_eq!(
            fg_at(&buffer, &text, "/etc/sysctl.d/99-temper-kernel.conf"),
            theme::ACCENT
        );
        assert_eq!(
            fg_at(
                &buffer,
                &text,
                "tuned: throughput-performance (2 sysctl keys)"
            ),
            theme::WARN
        );
        // Conflict tuned owner: warn. Non-conflict tuned owner: accent.
        assert_eq!(
            fg_after(&buffer, &text, "vm.swappiness", "tuned:balanced"),
            theme::WARN
        );
        assert_eq!(
            fg_after(&buffer, &text, "net.core.somaxconn", "tuned:balanced"),
            theme::ACCENT
        );
        // temper-persisted row: ok. kernel-only row: muted.
        assert_eq!(
            fg_after(&buffer, &text, "net.ipv4.ip_forward", "temper"),
            theme::OK
        );
        assert_eq!(
            fg_after(&buffer, &text, "fs.file-max", "kernel"),
            theme::MUTED
        );

        // Inactive tuned renders muted "tuned: none" without a key count.
        app.kernel.sysctl_active_tuned = "none".into();
        let (buffer, text) = frame_cells(&mut app, 130, 34);
        assert!(text.contains("tuned: none"), "{text}");
        assert!(!text.contains("(2 sysctl keys)"), "{text}");
        assert_eq!(fg_at(&buffer, &text, "tuned: none"), theme::MUTED);
    }

    #[test]
    fn kernel_tuned_choice_uses_fallback_profiles_and_prepends_current() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 2;
        app.kernel.limits_loaded = true;
        app.kernel.limits = Some(crate::kernel::LimitsSnapshot {
            tuned: "Current active profile: latency-performance".into(),
            tuned_installed: true,
            tuned_service_active: true,
            tuned_available: Vec::new(),
            ..Default::default()
        });
        app.kernel.limits_selected = 1;
        app.kernel.limits_last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                let values: Vec<&str> = modal.options.iter().map(|o| o.0.as_str()).collect();
                assert_eq!(
                    values,
                    vec![
                        "latency-performance",
                        "virtual-guest",
                        "throughput-performance",
                        "balanced",
                        "powersave",
                        "network-latency",
                    ]
                );
                assert_eq!(modal.options[modal.selected].0, "latency-performance");
            }
            other => panic!("expected tuned profile choice, got {other:?}"),
        }

        // A current profile already in the fallback list is not duplicated.
        app.overlay = None;
        app.kernel.limits = Some(crate::kernel::LimitsSnapshot {
            tuned: "Current active profile: balanced".into(),
            tuned_installed: true,
            tuned_service_active: true,
            tuned_available: Vec::new(),
            ..Default::default()
        });
        app.kernel.limits_selected = 1;
        app.kernel.limits_last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                let values: Vec<&str> = modal.options.iter().map(|o| o.0.as_str()).collect();
                assert_eq!(
                    values,
                    vec![
                        "virtual-guest",
                        "throughput-performance",
                        "balanced",
                        "powersave",
                        "network-latency",
                    ]
                );
                assert_eq!(modal.options[modal.selected].0, "balanced");
            }
            other => panic!("expected tuned profile choice, got {other:?}"),
        }
    }

    #[test]
    fn packages_epel_action_is_hidden_on_fedora_and_shown_on_rhel_clones() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Packages);
        app.set_active_sub(0);
        app.env.os_family = "rhel".into();
        app.env.os_id = "fedora".into();
        app.env.os_pretty_name = "Fedora 45".into();
        let text = frame_text(&mut app, 160, 30);
        assert!(!text.contains("[E] EPEL"), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE));
        assert!(app.overlay.is_none(), "{:?}", app.overlay);

        app.env.os_id = "rocky".into();
        app.env.os_pretty_name = "Rocky Linux 9".into();
        let text = frame_text(&mut app, 160, 30);
        assert!(text.contains("[E] EPEL"), "{text}");
        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Confirm(modal)) => {
                assert!(matches!(modal.action, app::ConfirmAction::EnableEpel));
            }
            other => panic!("expected EPEL confirmation, got {other:?}"),
        }
    }

    #[test]
    fn kernel_limits_shows_real_values_custom_profile_and_dynamic_profiles() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 2;
        app.kernel.limits_loaded = true;
        app.kernel.limits = Some(crate::kernel::LimitsSnapshot {
            tuned: "Current active profile: custom-profile".into(),
            tuned_installed: true,
            tuned_service_active: true,
            tuned_available: vec![
                "balanced".into(),
                "custom-profile".into(),
                "throughput-performance".into(),
            ],
            tuned_custom_path: "/etc/tuned/profiles/custom-profile/tuned.conf".into(),
            tuned_custom_exists: true,
            tuned_sysctl_count: 7,
            bbr_active: false,
            osrelease: "6.8.0-test".into(),
            cmdline: "quiet".into(),
            journald_max_use: "500M".into(),
            journald_max_retention: "1month".into(),
            nofile_system: "524288".into(),
            nofile_limits: "1048576".into(),
            limits: vec![("* soft nofile".into(), "1048576".into())],
        });
        app.kernel.limits_selected = 1;
        app.kernel.limits_last_selected = None;
        let text = frame_text(&mut app, 140, 36);
        assert!(text.contains("Tuned & Limits"), "{text}");
        assert!(text.contains("cubic (BBR inactive)"), "{text}");
        assert!(text.contains("custom-profile"), "{text}");
        assert!(text.contains("service active"), "{text}");
        assert!(text.contains("7 tuned sysctl keys"), "{text}");
        assert!(text.contains("3 profiles available"), "{text}");
        assert!(text.contains("Custom profile"), "{text}");
        assert!(
            text.contains("/etc/tuned/profiles/custom-profile/tuned.conf"),
            "{text}"
        );
        assert!(text.contains("(exists)"), "{text}");
        assert!(text.contains("SystemMaxUse=500M"), "{text}");
        assert!(text.contains("MaxRetentionSec=1month"), "{text}");
        assert!(text.contains("DefaultLimitNOFILE=524288"), "{text}");
        assert!(text.contains("login limits=1048576"), "{text}");
        assert!(!text.contains('…'), "{text}");

        // Row 1 opens the dynamic tuned_available list with the active profile selected.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "kernel-tuned-profile");
                let values: Vec<&str> = modal.options.iter().map(|o| o.0.as_str()).collect();
                assert_eq!(
                    values,
                    vec!["balanced", "custom-profile", "throughput-performance"]
                );
                assert_eq!(modal.options[modal.selected].0, "custom-profile");
                assert_eq!(
                    modal.custom_input.as_ref().map(|i| i.value().to_string()),
                    Some("custom-profile".into())
                );
            }
            other => panic!("expected tuned profile choice, got {other:?}"),
        }
    }

    #[test]
    fn containers_runtime_down_autoscrolls_and_space_activates() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers_sub = 3;
        app.containers.runtime_rx = None;
        app.containers.action_rx = None;
        let mut docker_settings: Vec<(String, String)> = (0..20)
            .map(|i| (format!("Setting {i}"), format!("value {i}")))
            .collect();
        docker_settings.push(("Log driver".into(), "json-file".into()));
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
            docker: crate::containers::ContainerRuntime {
                name: "Docker".into(),
                installed: true,
                version: "Docker version 27.3.1".into(),
                service: "active".into(),
                settings: docker_settings,
            },
            podman: crate::containers::ContainerRuntime {
                name: "Podman".into(),
                ..Default::default()
            },
            rootless_users: Vec::new(),
            compose: vec![("docker compose".into(), "2.29.7".into())],
            network: vec![(
                "Docker registry mirrors".into(),
                "https://mirror.example.com".into(),
            )],
            disk: vec!["Images 12 4 1.2GB 800MB".into()],
        });
        app.containers.runtime_selected = 0;
        app.containers.runtime_last_selected = None;
        app.containers.runtime_scroll = 0;
        let initial = frame_text(&mut app, 120, 18);
        assert!(initial.contains("Editable settings"), "{initial}");

        // Manual PageDown scroll is preserved by the next frame.
        app.containers.runtime_scroll = 0;
        app.containers.runtime_last_selected = Some(0);
        let _ = frame_text(&mut app, 120, 18);
        assert_eq!(app.containers.runtime_scroll, 0);
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_scroll, 10);
        let _ = frame_text(&mut app, 120, 18);
        assert_eq!(app.containers.runtime_scroll, 10);

        // Reset to the top without changing selection, then Down auto-scrolls
        // so the selected editable setting (and its section heading) appears.
        app.containers.runtime_scroll = 0;
        app.containers.runtime_selected = 0;
        app.containers.runtime_last_selected = Some(0);
        let _ = frame_text(&mut app, 120, 18);
        assert_eq!(app.containers.runtime_scroll, 0);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_selected, 1);
        assert_eq!(app.containers.runtime_last_selected, None);
        let after = frame_text(&mut app, 120, 18);
        assert!(after.contains("Editable settings"), "{after}");
        assert!(app.containers.runtime_scroll > 0);

        // Space activates the selected runtime setting without breaking PgDn.
        app.containers.runtime_selected = 3;
        app.containers.runtime_last_selected = Some(3);
        let before = app.settings.get("podman_unprivileged_ports").to_string();
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        let after_toggle = app.settings.get("podman_unprivileged_ports").to_string();
        assert_ne!(before, after_toggle);
        app.containers.runtime_scroll = 0;
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.containers.runtime_scroll, 10);
        let _ = frame_text(&mut app, 120, 18);
        assert_eq!(app.containers.runtime_scroll, 10);
    }

    #[test]
    fn select_modal_autoscroll_pins_footer_and_choice_omits_duplicate_descs() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        let meta = crate::tui::meta::setting_meta_by_key("timezone").expect("timezone meta");
        let options_len = match meta.kind {
            crate::tui::meta::SettingKind::SelectOrCustom(options) => options.len(),
            other => panic!("timezone must be SelectOrCustom, got {other:?}"),
        };
        app.overlay = Some(app::Overlay::Select(app::SelectModal {
            title: "Timezone".into(),
            meta,
            selected: options_len,
            scroll: 0,
        }));
        let lines = frame_lines(&mut app, 100, 16);
        let text = lines.join("\n");
        assert!(text.contains("+ Custom value"), "{text}");
        assert!(text.contains("[Enter] Select"), "{text}");
        assert!(text.contains("[Esc] Cancel"), "{text}");
        assert!(text.contains("Env:"), "{text}");
        assert!(!text.contains("Use UTC"), "{text}");
        let scroll = match &app.overlay {
            Some(app::Overlay::Select(modal)) => modal.scroll,
            other => panic!("select modal missing: {other:?}"),
        };
        assert!(scroll > 0, "select modal did not auto-scroll");
        // The pinned footer stayed clickable while the body scrolled.
        let footer_y = lines
            .iter()
            .position(|line| line.contains("[Enter] Select"))
            .unwrap();
        let footer_x = char_pos(&lines[footer_y], "[Enter] Select");
        assert_eq!(
            app.hitmap.hit(footer_x as u16, footer_y as u16),
            Some(&crate::tui::hitmap::HitAction::FooterKey("Enter".into()))
        );

        // Choice modal: duplicate/empty descriptions render no extra lines,
        // and selected rows highlight full width.
        let choice = app::ChoiceModal {
            title: "Clean options".into(),
            prompt: "Choose".into(),
            options: vec![
                ("alpha".into(), "alpha".into(), "alpha".into()),
                ("beta".into(), "beta".into(), String::new()),
                (
                    "gamma".into(),
                    "gamma".into(),
                    "Gamma has a useful description".into(),
                ),
            ],
            allow_custom: false,
            custom_input: None,
            selected: 0,
            scroll: 0,
            target_key: "clean".into(),
        };
        app.overlay = Some(app::Overlay::Choice(choice));
        let (buffer, text) = frame_cells(&mut app, 100, 20);
        assert_eq!(text.matches("alpha").count(), 1, "{text}");
        assert_eq!(text.matches("beta").count(), 1, "{text}");
        assert!(text.contains("Gamma has a useful description"), "{text}");
        let lines = frame_lines(&mut app, 100, 20);
        let row = lines
            .iter()
            .position(|line| line.contains("alpha"))
            .expect("alpha row");
        let line = &lines[row];
        let sel_x = char_pos(line, "alpha");
        let cells = &buffer.content()[row * 100..(row + 1) * 100];
        let highlighted: Vec<usize> = cells
            .iter()
            .enumerate()
            .filter(|(_, c)| c.bg == crate::tui::theme::SELECT_BG)
            .map(|(i, _)| i)
            .collect();
        assert!(
            highlighted.contains(&sel_x),
            "selected label not highlighted: {line}"
        );
        assert!(
            highlighted.len() >= 60,
            "selected row not full width ({} highlighted cells): {line}",
            highlighted.len()
        );
        let first = *highlighted.first().unwrap();
        let last = *highlighted.last().unwrap();
        assert_eq!(last - first + 1, highlighted.len(), "{line}");

        // Closed sysctl choices are enforced by the modal path.
        app.overlay = None;
        app.switch_section(app::Section::Kernel);
        app.kernel_sub = 0;
        app.kernel.sysctl_loaded = true;
        app.kernel.sysctl = vec![crate::kernel::SysctlRow {
            key: "net.ipv4.tcp_syncookies".into(),
            value: "1".into(),
            persisted: "1".into(),
            ..Default::default()
        }];
        app.kernel.sysctl_selected = 0;
        app.kernel.sysctl_last_selected = None;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "sysctl-edit:net.ipv4.tcp_syncookies");
                assert!(!modal.allow_custom);
                assert!(modal.options.iter().any(|(_, label, desc)| label == "1"
                    && desc == "Protect against SYN floods (recommended)"));
            }
            other => panic!("expected closed sysctl choice, got {other:?}"),
        }
    }

    #[test]
    fn dashboard_wide_resources_align_percent_suffixes_on_base_surface() {
        let mut app = test_app();
        app.switch_section(app::Section::Dashboard);
        app.system_state.dashboard = Some(crate::tui::views::system::SystemDashboard {
            os: "Ubuntu 24.04".into(),
            family: "debian".into(),
            pkg_mgr: "apt".into(),
            kernel: "6.8.0".into(),
            arch: "x86_64".into(),
            cpu: "Test CPU".into(),
            cores: 4,
            virt: "kvm".into(),
            hostname: "srv".into(),
            uptime: "1h 0m".into(),
            load: "0.1 / 0.1 / 0.1".into(),
            timezone: "UTC".into(),
            ntp: "synchronized".into(),
            swap_detail: "none".into(),
            primary_ip: "192.0.2.10".into(),
            firewall_active: true,
            firewall_backend: "ufw".into(),
            firewall_rules_count: 3,
            ssh_port: "22".into(),
            ssh_password_auth: "no".into(),
            ssh_root_login: "no".into(),
            fail2ban_state: "active".into(),
            mac_kind: crate::mac::MacKind::SeLinux,
            mac_state: "Enforcing (targeted)".into(),
            mac_enforcing: true,
            failed_units: 0,
            reboot_required: false,
        });
        let (buffer, text) = frame_cells(&mut app, 150, 40);
        let lines: Vec<String> = text
            .chars()
            .collect::<Vec<_>>()
            .chunks(150)
            .map(|c| c.iter().collect())
            .collect();
        let res_row = lines
            .iter()
            .position(|line| line.contains("Resources"))
            .expect("resources card");
        let gauge_rows: Vec<usize> = lines
            .iter()
            .enumerate()
            .skip(res_row)
            .filter(|(_, line)| line.contains('[') && line.contains(']'))
            .take(3)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(gauge_rows.len(), 3, "{text}");
        let mut pct_cols = Vec::new();
        for &row in &gauge_rows {
            let line = &lines[row];
            if let Some(byte) = line.find('%') {
                let col = line[..byte].chars().count();
                pct_cols.push(col);
                let cell = &buffer.content()[row * 150 + col];
                assert_eq!(cell.bg, crate::tui::theme::BG, "row {row}: {line}");
                assert!(
                    matches!(
                        cell.fg,
                        crate::tui::theme::ACCENT
                            | crate::tui::theme::OK
                            | crate::tui::theme::WARN
                            | crate::tui::theme::ERR
                    ),
                    "row {row}: {line}"
                );
                let inner = line.find(']').unwrap();
                let bar_cell = &buffer.content()[row * 150 + inner];
                assert_eq!(bar_cell.bg, crate::tui::theme::BG, "row {row}: {line}");
            } else {
                // Unconfigured swap: a muted, fixed 5-char placeholder.
                assert!(line.contains("   --"), "row {row}: {line}");
            }
            let end = line.find(']').expect("meter end");
            let cell = &buffer.content()[row * 150 + end];
            assert_eq!(cell.bg, crate::tui::theme::BG, "row {row}: {line}");
        }
        if pct_cols.len() >= 2 {
            assert!(
                pct_cols.iter().all(|c| *c == pct_cols[0]),
                "percent suffixes misaligned: {:?}",
                pct_cols
            );
        }
    }

    #[test]
    fn triage_cpu_pressure_percentages_share_columns() {
        let mut app = test_app();
        app.switch_section(app::Section::Diagnostics);
        app.diagnostics_sub = 1;
        app.triage.rx = None;
        app.triage.report = Some(crate::triage::TriageReport {
            cpu: crate::triage::CpuSample {
                user: 1.5,
                system: 98.5,
                iowait: 12.0,
                steal: 0.0,
                idle: 2.0,
            },
            cpu_level: Some(crate::triage::Level::Crit),
            cpu_notes: Vec::new(),
            inodes: Vec::new(),
            oom: Vec::new(),
            tcp: std::collections::BTreeMap::new(),
            tcp_notes: Vec::new(),
            collected: "now".into(),
        });
        let lines = frame_lines(&mut app, 120, 30);
        let user = lines
            .iter()
            .find(|line| line.contains("User") && line.contains("1.5%"))
            .unwrap_or_else(|| panic!("user cpu row missing: {lines:?}"));
        let system = lines
            .iter()
            .find(|line| line.contains("System") && line.contains("98.5%"))
            .unwrap_or_else(|| panic!("system cpu row missing: {lines:?}"));
        assert_eq!(
            char_pos(user, "%"),
            char_pos(system, "%"),
            "percent columns differ:\n{user}\n{system}"
        );
        assert_eq!(
            char_pos(user, "["),
            char_pos(system, "["),
            "meter bars differ:\n{user}\n{system}"
        );
    }
    #[test]
    fn header_target_user_badge_is_clickable_and_opens_switcher() {
        let mut app = test_app();
        app.settings.admin_user = "root".into();
        app.refresh_target_user();
        app.section = app::Section::Dashboard;
        let lines = frame_lines(&mut app, 110, 30);
        let header_row = 1usize;
        let header = &lines[header_row];
        assert!(
            header.contains("root") || header.contains("user: root"),
            "{header}"
        );
        let mut target_x: Option<u16> = None;
        for x in 0..110u16 {
            if app.hitmap.hit(x, header_row as u16)
                == Some(&crate::tui::hitmap::HitAction::SelectTargetUser)
            {
                target_x = Some(x);
                break;
            }
        }
        let x = target_x.expect("target user badge must register a hit target");
        app.handle_hit(crate::tui::hitmap::HitAction::SelectTargetUser);
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.title, "Target User — active account for all modules");
                assert_eq!(
                    modal.prompt,
                    "All user-scoped settings (SSH, rootless Podman, ~/.config, shell) apply to this account."
                );
                assert_eq!(modal.target_key, "target_user");
                assert!(modal.allow_custom);
                assert_eq!(modal.options[0].0, "root");
                assert_eq!(modal.options[0].1, "root (system / root account only)");
            }
            other => panic!("expected Target User choice modal, got {other:?}"),
        }
        let _ = x;
    }

    #[test]
    fn header_update_badge_and_target_user_hitboxes_match_rendered_cells() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = test_app();
        app.glyphs = crate::tui::glyphs::Glyphs { utf8: true };
        app.settings.admin_user = "root".into();
        app.refresh_target_user();
        app.section = app::Section::Dashboard;
        app.tools.update.latest = Some("9.9.9".into());
        let width = 110u16;
        let backend = TestBackend::new(width, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let row = 1usize;
        let mut update_xs = Vec::new();
        let mut target_xs = Vec::new();
        for x in 0..width {
            match app.hitmap.hit(x, row as u16) {
                Some(crate::tui::hitmap::HitAction::OpenUpdate) => update_xs.push(x),
                Some(crate::tui::hitmap::HitAction::SelectTargetUser) => target_xs.push(x),
                _ => {}
            }
        }
        assert!(!update_xs.is_empty(), "update badge hitbox missing");
        assert!(!target_xs.is_empty(), "target user hitbox missing");
        let buffer = terminal.backend().buffer();
        let cells = &buffer.content()[row * width as usize..(row + 1) * width as usize];
        let update_text: String = update_xs
            .iter()
            .map(|x| cells[*x as usize].symbol())
            .collect();
        let target_text: String = target_xs
            .iter()
            .map(|x| cells[*x as usize].symbol())
            .collect();
        assert_eq!(update_text, "[↑ v9.9.9]", "{update_text:?}");
        assert!(target_text.contains("root"), "{target_text:?}");
        assert!(
            target_text.starts_with('👤') || target_text.starts_with("user:"),
            "{target_text:?}"
        );
        // The update badge sits immediately to the left of the target badge.
        assert!(update_xs.iter().all(|x| *x < target_xs[0]));
    }

    #[test]
    fn ctrl_u_opens_target_user_switcher_and_commits_resolution() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        match app.overlay.as_mut() {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "target_user");
                modal.selected = 0;
            }
            other => panic!("expected target user switcher, got {other:?}"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.settings.admin_user, "root");
        assert_eq!(app.resolved_target_user.name, "root");
        assert!(app.resolved_target_user.is_root);
        assert_eq!(
            app.resolved_target_user.source,
            crate::sys::TargetUserSource::Explicit
        );
        assert!(app.overlay.is_none());
        let status = app.status.as_ref().expect("target user toast");
        assert!(
            status.text.contains("Target user set to root"),
            "{}",
            status.text
        );
        // Account-scoped views were invalidated and kicked off refresh threads.
        assert!(app.stacks.rx.is_some());
        assert!(app.containers.rx.is_some());
        assert!(app.containers.images_rx.is_some());
        assert!(app.containers.runtime_rx.is_some());
        assert!(app.ssh_view.rx.is_some());
    }

    #[test]
    fn setup_shows_target_user_and_target_user_alias_metadata() {
        let meta = crate::tui::meta::setting_meta_by_key("admin_user").expect("admin_user meta");
        assert_eq!(meta.label, "Target user");
        assert_eq!(meta.env, "TEMPER_TARGET_USER (alias: TEMPER_ADMIN_USER)");
        assert_eq!(
            meta.desc,
            "Global target account for all user-scoped settings (SSH keys & sudo, rootless Podman/containers, ~/.config files, lsd/shell aliases). Set to 'root' for root-only, leave empty to auto-detect the logged-in sudo user, or enter a non-root username (created automatically if missing)."
        );
        assert_eq!(
            meta.hint,
            "e.g. mahdi, deploy, or root (empty = auto-detect)"
        );
        let group = crate::tui::meta::groups_for_module("ssh")
            .into_iter()
            .find(|g| g.id == "ssh_admin")
            .expect("ssh_admin group");
        assert_eq!(group.title, "Target user");
        assert!(crate::sys::module_labels()
            .get("ssh")
            .copied()
            .unwrap_or("")
            .contains("Target user, sudo, SSH keys, SSH hardening"));
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        app.setup.module_idx = crate::sys::MODULE_ORDER
            .iter()
            .position(|m| *m == "ssh")
            .expect("ssh module index");
        app.setup.selected_row = app
            .current_tree_rows()
            .iter()
            .position(|row| {
                matches!(
                    row,
                    crate::tui::meta::TreeRow::Setting { meta, .. } if meta.key == "admin_user"
                )
            })
            .unwrap_or(0);
        app.setup.focus = app::Focus::Tree;
        app.setup.last_tree_row = usize::MAX;
        let text = frame_text(&mut app, 130, 40);
        assert!(text.contains("Target user"), "{text}");
    }

    #[test]
    fn proxy_selected_status_row_uses_full_width_selected_style() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = test_app();
        app.switch_section(app::Section::Proxy);
        app.settings.proxy_enabled = "0".into();
        app.proxy_view.detected = "http://10.0.0.1:3128".into();
        app.proxy_view.selected = 0;
        app.proxy_view.last_selected = Some(0);
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let width = 100usize;
        let rows: Vec<Vec<&ratatui::buffer::Cell>> = terminal
            .backend()
            .buffer()
            .content()
            .chunks(width)
            .map(|r| r.iter().collect())
            .collect();
        let row = rows
            .iter()
            .find(|r| {
                r.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .contains("Status")
            })
            .expect("Status row");
        let start = (25..width)
            .find(|x| {
                row[*x].symbol() == "S"
                    && row[*x + 1].symbol() == "t"
                    && row[*x + 2].symbol() == "a"
            })
            .expect("Status cell in content pane");
        assert_eq!(row[start].symbol(), "S");
        for cell in &row[start..(start + 55).min(width - 1)] {
            assert_eq!(
                cell.bg,
                crate::tui::theme::SELECT_BG,
                "selected cell {:?} not on SELECT_BG",
                cell.symbol()
            );
            assert_eq!(
                cell.fg,
                crate::tui::theme::TEXT_BRIGHT,
                "selected cell {:?} not bright",
                cell.symbol()
            );
        }
    }

    #[test]
    fn containers_runtime_selected_setting_row_is_full_width_multiline() {
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers_sub = 3;
        app.containers.runtime_rx = None;
        app.containers.action_rx = None;
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
            docker: crate::containers::ContainerRuntime {
                name: "Docker".into(),
                installed: true,
                version: "podman-docker shim (Podman emulating docker; not Docker Engine)".into(),
                service: "podman.socket: active".into(),
                settings: vec![("Log driver".into(), "json-file".into())],
            },
            podman: crate::containers::ContainerRuntime {
                name: "Podman".into(),
                ..Default::default()
            },
            rootless_users: Vec::new(),
            compose: vec![("docker compose".into(), "2.29.7".into())],
            network: Vec::new(),
            disk: Vec::new(),
        });
        app.settings.registry_mirror = format!("mirror.{}", "x".repeat(120));
        app.containers.runtime_selected = 1;
        app.containers.runtime_last_selected = None;
        app.containers.runtime_scroll = 0;
        let lines = frame_lines(&mut app, 70, 36);
        let text = lines.join("\n");
        assert!(text.contains("Registry mirror"), "{text}");
        assert!(text.contains("podman-docker shim"), "{text}");
        let y = lines
            .iter()
            .position(|line| line.contains("Registry mirror"))
            .unwrap();
        let x = char_pos(&lines[y], "Registry") as u16;
        assert_eq!(
            app.hitmap.hit(x, y as u16),
            Some(&crate::tui::hitmap::HitAction::RuntimeSettingRow(1))
        );
        // A wrapped value keeps the whole multi-line row clickable.
        assert_eq!(
            app.hitmap.hit(x, (y + 1) as u16),
            Some(&crate::tui::hitmap::HitAction::RuntimeSettingRow(1))
        );
    }

    #[test]
    fn containers_stacks_render_rootless_owner_label() {
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers_sub = 0;
        app.stacks.rx = None;
        app.stacks.action_rx = None;
        app.stacks.stacks = vec![crate::stacks::Stack {
            name: "haproxy".into(),
            dir: "/home/mahdi/apps/haproxy".into(),
            compose_file: "/home/mahdi/apps/haproxy/compose.yaml".into(),
            runtime: "podman".into(),
            owner: "mahdi".into(),
            status: "running".into(),
            services: vec!["haproxy (running)".into()],
            env_exists: true,
        }];
        app.stacks.selected = 0;
        let text = frame_text(&mut app, 120, 30);
        assert!(text.contains("podman (mahdi)"), "{text}");
    }

    #[test]
    fn containers_runtime_shows_rootless_users_and_config_scope_modal() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers_sub = 3;
        app.containers.runtime_rx = None;
        app.containers.action_rx = None;
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
            docker: crate::containers::ContainerRuntime {
                name: "Docker".into(),
                installed: true,
                version: "Docker version 27.3.1".into(),
                service: "active".into(),
                settings: Vec::new(),
            },
            podman: crate::containers::ContainerRuntime {
                name: "Podman".into(),
                installed: true,
                version: "podman version 5.0.0".into(),
                service: "podman.socket (rootful): active".into(),
                settings: Vec::new(),
            },
            rootless_users: vec![crate::containers::RootlessPodmanUser {
                name: "mahdi".into(),
                uid: 1000,
                gid: 1000,
                home: "/home/mahdi".into(),
                socket_path: "/run/user/1000/podman/podman.sock".into(),
                socket_active: true,
                linger: true,
                has_user_config: true,
            }],
            compose: Vec::new(),
            network: Vec::new(),
            disk: Vec::new(),
        });
        app.containers.runtime_selected = 0;
        app.containers.runtime_last_selected = None;
        app.containers.runtime_scroll = 0;
        let text = frame_text(&mut app, 120, 40);
        for needle in [
            "Podman config scope",
            "Rootless Podman users",
            "mahdi",
            "Socket",
            "active",
            "Linger",
            "enabled",
            "WARN ~/.config/containers overrides /etc/containers",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(app::Overlay::Choice(modal)) => {
                assert_eq!(modal.target_key, "podman-config-scope");
                let labels: Vec<&str> = modal.options.iter().map(|(_, l, _)| l.as_str()).collect();
                assert!(labels.contains(&"System (/etc/containers)"), "{labels:?}");
                assert!(
                    labels.contains(&"User: mahdi (~/.config/containers)"),
                    "{labels:?}"
                );
            }
            other => panic!("expected Podman config scope choice modal, got {other:?}"),
        }
        let modal_text = frame_text(&mut app, 120, 40);
        assert!(modal_text.contains("Podman config scope"), "{modal_text}");
        assert!(
            modal_text.contains("System (/etc/containers)"),
            "{modal_text}"
        );
    }

    #[test]
    fn containers_runtime_rootless_rows_use_semantic_colors() {
        let mut app = test_app();
        app.switch_section(app::Section::Containers);
        app.containers_sub = 3;
        app.containers.runtime_rx = None;
        app.containers.action_rx = None;
        app.containers.runtime = Some(crate::containers::RuntimeSnapshot {
            rootless_users: vec![
                crate::containers::RootlessPodmanUser {
                    name: "idle".into(),
                    uid: 1001,
                    gid: 1001,
                    home: "/home/idle".into(),
                    socket_path: "/run/user/1001/podman/podman.sock".into(),
                    socket_active: false,
                    linger: false,
                    has_user_config: false,
                },
                crate::containers::RootlessPodmanUser {
                    name: "mahdi".into(),
                    uid: 1000,
                    gid: 1000,
                    home: "/home/mahdi".into(),
                    socket_path: "/run/user/1000/podman/podman.sock".into(),
                    socket_active: true,
                    linger: true,
                    has_user_config: true,
                },
            ],
            ..Default::default()
        });
        app.containers.runtime_selected = 0;
        app.containers.runtime_last_selected = None;
        app.containers.runtime_scroll = 0;
        let (buffer, text) = frame_cells(&mut app, 125, 45);
        assert_eq!(
            fg_at(&buffer, &text, "WARN ~/.config"),
            crate::tui::theme::WARN
        );
        assert_eq!(
            fg_at(&buffer, &text, "system defaults"),
            crate::tui::theme::MUTED
        );
        assert_eq!(fg_at(&buffer, &text, "inactive"), crate::tui::theme::MUTED);
        assert_eq!(fg_at(&buffer, &text, "enabled"), crate::tui::theme::OK);
    }

    fn sample_selinux_snapshot() -> crate::mac::MacSnapshot {
        crate::mac::MacSnapshot {
            kind: crate::mac::MacKind::SeLinux,
            selinux: Some(crate::mac::SeLinuxStatus {
                live_mode: "Enforcing".into(),
                boot_mode: "enforcing".into(),
                policy_type: "targeted".into(),
                semanage_installed: true,
                audit2why_installed: true,
                autorelabel_pending: false,
            }),
            apparmor: None,
            booleans: vec![crate::mac::SeBoolean {
                name: "httpd_can_network_connect".into(),
                live: true,
                persistent: true,
                description: "Allow HTTPD to connect to the network".into(),
            }],
            ports: vec![crate::mac::SePort {
                port_type: "http_port_t".into(),
                proto: "tcp".into(),
                ports: "80, 443".into(),
            }],
            denials: vec![crate::mac::MacDenial {
                timestamp: "1700000000.123".into(),
                comm: "httpd".into(),
                source: "system_u:system_r:httpd_t:s0".into(),
                target: "system_u:object_r:foo_t:s0".into(),
                tclass: "file".into(),
                perms: "read write".into(),
                raw: "avc: denied { read write } for comm=\"httpd\" tclass=file".into(),
            }],
        }
    }

    fn sample_apparmor_snapshot() -> crate::mac::MacSnapshot {
        crate::mac::MacSnapshot {
            kind: crate::mac::MacKind::AppArmor,
            selinux: None,
            apparmor: Some(crate::mac::AppArmorStatus {
                active: true,
                profiles_loaded: 2,
                enforced: 1,
                complain: 1,
                unconfined: 3,
                utils_installed: true,
                profiles: vec![
                    crate::mac::AaProfile {
                        name: "/usr/bin/foo".into(),
                        mode: "enforce".into(),
                    },
                    crate::mac::AaProfile {
                        name: "/usr/bin/bar".into(),
                        mode: "complain".into(),
                    },
                ],
            }),
            booleans: Vec::new(),
            ports: Vec::new(),
            denials: vec![crate::mac::MacDenial {
                timestamp: "1700000000.124".into(),
                comm: "cat".into(),
                source: "/usr/bin/foo".into(),
                target: "/etc/shadow".into(),
                tclass: "open".into(),
                perms: "r".into(),
                raw: "apparmor=\"DENIED\" operation=\"open\" profile=\"/usr/bin/foo\" name=\"/etc/shadow\"".into(),
            }],
        }
    }

    #[test]
    fn mac_view_renders_all_subtabs_cleanly_for_selinux_and_apparmor() {
        let mut app = test_app();
        app.mac_kind = crate::mac::MacKind::SeLinux;
        app.switch_section(app::Section::Mac);
        app.mac.rx = None;
        app.mac.snapshot = Some(sample_selinux_snapshot());
        for sub in 0..4 {
            app.set_active_sub(sub);
            let text = frame_text(&mut app, 125, 45);
            assert!(!text.contains('…'), "SELinux sub-tab {sub}: {text}");
            assert!(text.contains("SELinux"), "sub-tab {sub}: {text}");
            assert!(
                text.contains("┌") && text.contains("┐"),
                "missing pane chrome on sub-tab {sub}: {text}"
            );
        }
        // Status rows are clickable and the sidebar label follows the kind.
        app.set_active_sub(0);
        let text = frame_text(&mut app, 125, 45);
        assert!(text.contains("Live Mode"), "{text}");
        assert!(text.contains("Boot Mode"), "{text}");
        assert!(text.contains("Policy Type"), "{text}");
        assert!(text.contains("Restorecon Path"), "{text}");

        let mut aa = test_app();
        aa.mac_kind = crate::mac::MacKind::AppArmor;
        aa.switch_section(app::Section::Mac);
        aa.mac.rx = None;
        aa.mac.snapshot = Some(sample_apparmor_snapshot());
        for sub in 0..3 {
            aa.set_active_sub(sub);
            let text = frame_text(&mut aa, 125, 45);
            assert!(!text.contains('…'), "AppArmor sub-tab {sub}: {text}");
            assert!(text.contains("AppArmor"), "sub-tab {sub}: {text}");
            assert!(
                text.contains("┌") && text.contains("┐"),
                "missing pane chrome on AppArmor sub-tab {sub}: {text}"
            );
        }
        aa.set_active_sub(1);
        let text = frame_text(&mut aa, 125, 45);
        assert!(text.contains("PROFILE"), "{text}");
        assert!(text.contains("/usr/bin/foo"), "{text}");
        aa.set_active_sub(2);
        let text = frame_text(&mut aa, 125, 45);
        assert!(text.contains("/etc/shadow"), "{text}");
    }

    #[test]
    fn mac_filter_bar_paste_empty_state_and_dynamic_header_render() {
        let mut app = test_app();
        app.mac_kind = crate::mac::MacKind::SeLinux;
        app.switch_section(app::Section::Mac);
        app.mac.rx = None;
        app.mac.snapshot = Some(sample_selinux_snapshot());
        app.set_active_sub(1);
        app.mac.booleans_selected = 7;
        app.mac.filter_editing = true;
        let text = frame_text(&mut app, 125, 45);
        assert!(text.contains("Filter (editing): "), "{text}");
        assert!(text.contains("SECURITY › SELinux"), "{text}");

        app.handle_paste("httpd");
        assert_eq!(app.mac.filter.value(), "httpd");
        assert_eq!(app.mac.booleans_selected, 0);
        app.mac.filter_editing = false;
        let text = frame_text(&mut app, 125, 45);
        assert!(text.contains("Filter: httpd"), "{text}");
        assert!(text.contains("httpd_can_network_connect"), "{text}");

        app.mac.filter.clear();
        app.mac.filter.handle_paste("no-such-boolean");
        let text = frame_text(&mut app, 125, 45);
        assert!(
            text.contains("No SELinux booleans match the filter."),
            "{text}"
        );

        app.set_active_sub(2);
        app.mac.filter.handle_paste("no-such-boolean");
        let text = frame_text(&mut app, 125, 45);
        assert!(text.contains("Filter: no-such-boolean"), "{text}");
        assert!(
            text.contains("No SELinux port labels match the filter."),
            "{text}"
        );

        app.mac_kind = crate::mac::MacKind::AppArmor;
        app.set_active_sub(1);
        app.mac.filter.handle_paste("no-such-boolean");
        let text = frame_text(&mut app, 125, 45);
        assert!(
            text.contains("No AppArmor profiles match the filter."),
            "{text}"
        );
        assert!(text.contains("SECURITY › AppArmor"), "{text}");

        app.mac_kind = crate::mac::MacKind::None;
        let text = frame_text(&mut app, 125, 45);
        assert!(text.contains("SECURITY › SELinux/MAC"), "{text}");
    }

    #[test]
    fn reset_highlighted_resyncs_target_user_after_admin_user_reset() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.switch_section(app::Section::Setup);
        app.setup.module_idx = crate::sys::MODULE_ORDER
            .iter()
            .position(|m| *m == "ssh")
            .expect("ssh module index");
        app.settings.admin_user = "temper-reset-test-user".into();
        app.refresh_target_user();
        assert_eq!(app.resolved_target_user.name, "temper-reset-test-user");
        app.setup.selected_row = app
            .current_tree_rows()
            .iter()
            .position(|row| {
                matches!(
                    row,
                    crate::tui::meta::TreeRow::Setting { meta, .. } if meta.key == "admin_user"
                )
            })
            .expect("admin_user row");
        app.setup.focus = app::Focus::Tree;
        app.nav_focus = app::NavFocus::Content;
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(app.settings.admin_user, "");
        assert_ne!(app.resolved_target_user.name, "temper-reset-test-user");
        assert_eq!(
            app.resolved_target_user.name,
            crate::sys::TargetUser::resolve("").name
        );
    }

    #[test]
    fn dashboard_server_status_fits_all_seven_rows_without_scrollbar_on_125x45() {
        let mut app = test_app();
        app.switch_section(app::Section::Dashboard);
        app.system_state.dashboard_rx = None;
        app.system_state.dashboard = Some(crate::tui::views::system::SystemDashboard {
            os: "Fedora Linux 41".into(),
            family: "rhel".into(),
            pkg_mgr: "dnf".into(),
            kernel: "6.11.4".into(),
            arch: "x86_64".into(),
            cpu: "Test CPU".into(),
            cores: 4,
            virt: "none".into(),
            hostname: "vps-01".into(),
            uptime: "1h 0m".into(),
            load: "0.1 / 0.1 / 0.1".into(),
            timezone: "UTC".into(),
            ntp: "synchronized".into(),
            swap_detail: "none".into(),
            primary_ip: "192.0.2.10".into(),
            firewall_active: true,
            firewall_backend: "ufw".into(),
            firewall_rules_count: 3,
            ssh_port: "22".into(),
            ssh_password_auth: "no".into(),
            ssh_root_login: "no".into(),
            fail2ban_state: "active".into(),
            mac_kind: crate::mac::MacKind::SeLinux,
            mac_state: "Enforcing (targeted)".into(),
            mac_enforcing: true,
            failed_units: 0,
            reboot_required: false,
        });
        let text = frame_lines(&mut app, 125, 45).join("\n");
        for label in [
            "Firewall",
            "SSH",
            "Fail2ban",
            "SELinux",
            "Services",
            "Reboot",
            "Primary IP",
        ] {
            assert!(text.contains(label), "missing {label}: {text}");
        }
        assert!(text.contains("Enforcing (targeted)"), "{text}");
        assert_eq!(
            app.scroll_max
                .get(&crate::tui::hitmap::ScrollArea::DashboardNet)
                .copied()
                .unwrap_or(0),
            0,
            "Server Status triggered a scrollbar:\n{text}"
        );
    }

    fn guard_rs_files(root: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(root)
            .unwrap_or_else(|e| panic!("read_dir {}: {e}", root.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                guard_rs_files(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn guard_brace_counts(line: &str) -> (i32, i32) {
        let (mut opens, mut closes) = (0, 0);
        let mut in_string = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else if ch == '"' {
                in_string = true;
            } else if ch == '{' {
                opens += 1;
            } else if ch == '}' {
                closes += 1;
            }
        }
        (opens, closes)
    }

    fn guard_code_lines(path: &std::path::Path) -> Vec<(usize, String)> {
        let source = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let stripped: Vec<(usize, String)> = source
            .lines()
            .enumerate()
            .map(|(idx, line)| {
                let code = line.find("//").map_or(line, |pos| &line[..pos]);
                (idx + 1, code.to_string())
            })
            .collect();
        let mut kept = Vec::new();
        let mut idx = 0;
        while idx < stripped.len() {
            let (lineno, line) = &stripped[idx];
            if line.trim().starts_with("#[cfg(test)]") {
                // Trailing test modules are ignored entirely so their
                // assertions never trip the production-code guards.
                let next = stripped[idx + 1..]
                    .iter()
                    .map(|(_, text)| text.trim())
                    .find(|text| !text.is_empty());
                if matches!(next, Some(text) if text.starts_with("mod tests")) {
                    break;
                }
                // Skip any other test-only item (attribute plus its body).
                idx += 1;
                let mut saw_open = false;
                let mut depth = 0i32;
                while idx < stripped.len() {
                    let (_, item_line) = &stripped[idx];
                    let (opens, closes) = guard_brace_counts(item_line);
                    if opens > 0 {
                        saw_open = true;
                    }
                    depth += opens - closes;
                    let item_done =
                        (saw_open && depth <= 0) || (!saw_open && item_line.trim().ends_with(';'));
                    idx += 1;
                    if item_done {
                        break;
                    }
                }
                continue;
            }
            kept.push((*lineno, line.clone()));
            idx += 1;
        }
        kept
    }

    fn guard_enclosing_fn(lines: &[(usize, String)], at: usize) -> String {
        for (_, line) in lines[..=at].iter().rev() {
            let mut rest = line.trim_start();
            while let Some(stripped) = rest
                .strip_prefix("pub(crate) ")
                .or_else(|| rest.strip_prefix("pub "))
                .or_else(|| rest.strip_prefix("async "))
                .or_else(|| rest.strip_prefix("unsafe "))
                .or_else(|| rest.strip_prefix("const "))
            {
                rest = stripped;
            }
            if let Some(after_fn) = rest.strip_prefix("fn ") {
                let name: String = after_fn
                    .chars()
                    .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                    .collect();
                if !name.is_empty() {
                    return name;
                }
            }
        }
        "<unknown>".to_string()
    }

    fn guard_scan(root: &std::path::Path, token: &str) -> Vec<(String, usize, String)> {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        guard_rs_files(root, &mut files);
        let mut hits = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(manifest)
                .unwrap_or(&path)
                .display()
                .to_string();
            let lines = guard_code_lines(&path);
            for (idx, (lineno, line)) in lines.iter().enumerate() {
                if line.contains(token) {
                    hits.push((rel.clone(), *lineno, guard_enclosing_fn(&lines, idx)));
                }
            }
        }
        hits
    }

    #[test]
    fn tui_background_spawns_go_through_spawn_bg() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let hits = guard_scan(&manifest.join("src/tui"), "thread::spawn");
        let bad: Vec<String> = hits
            .iter()
            .filter(|(file, _, func)| {
                !(file.as_str() == "src/tui/app.rs"
                    && (func.as_str() == "spawn_bg" || func.as_str() == "start_runner"))
            })
            .map(|(file, line, func)| format!("{file}:{line}: thread::spawn inside fn {func}"))
            .collect();
        assert!(
            bad.is_empty(),
            "TUI thread::spawn is only allowed in app::spawn_bg or App::start_runner:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn tui_views_avoid_direct_command_spawns() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let hits = guard_scan(&manifest.join("src/tui/views"), "Command::new");
        let bad: Vec<String> = hits
            .iter()
            .filter(|(file, _, _)| file.as_str() != "src/tui/views/system.rs")
            .map(|(file, line, func)| format!("{file}:{line}: Command::new inside fn {func}"))
            .collect();
        assert!(
            bad.is_empty(),
            "TUI views must not spawn commands directly; only views/system.rs (SystemDashboard::collect) may:\n{}",
            bad.join("\n")
        );
    }
}
