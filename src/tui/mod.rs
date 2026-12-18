// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod app;
pub mod glyphs;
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
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);
    widgets::render_header(frame, chunks[0], app);
    widgets::render_tab_bar(frame, chunks[1], app);
    if app.runner.is_some() {
        views::runner::render(frame, chunks[2], app);
    } else {
        match app.active_tab {
            app::Tab::System => views::system::render(frame, chunks[2], app),
            app::Tab::Setup => views::setup::render(frame, chunks[2], app),
            app::Tab::Services => views::services::render(frame, chunks[2], app),
            app::Tab::Network => views::network::render(frame, chunks[2], app),
            app::Tab::Logs => views::logs::render(frame, chunks[2], app),
            app::Tab::Tools => views::tools::render(frame, chunks[2], app),
            app::Tab::About => views::about::render(frame, chunks[2], app),
        }
    }
    widgets::render_telemetry(frame, chunks[3], app);
    widgets::render_footer(frame, chunks[4], app);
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
