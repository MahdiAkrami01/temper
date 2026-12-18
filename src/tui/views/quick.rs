// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, KeyMode, QuickField};
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

fn single_line(text: &str) -> String {
    let replaced = text.replace(['\r', '\n'], " ↵ ");
    if replaced.chars().count() > 54 {
        let mut out: String = replaced.chars().take(53).collect();
        out.push('…');
        out
    } else {
        replaced
    }
}

fn field_value(app: &App, field: QuickField) -> String {
    match field {
        QuickField::AdminUser => {
            if app.settings.admin_user.trim().is_empty() {
                "(empty - key installed for root)".into()
            } else {
                app.settings.admin_user.clone()
            }
        }
        QuickField::KeyMode => app.quick.key_mode.label().to_string(),
        QuickField::SshPubkey => match app.quick.key_mode {
            KeyMode::Paste => {
                if app.settings.ssh_pubkey.trim().is_empty() {
                    "(empty - paste a key)".into()
                } else {
                    single_line(&app.settings.ssh_pubkey)
                }
            }
            KeyMode::Import => "(from /root/.ssh/authorized_keys)".into(),
            KeyMode::Skip => "(skipped)".into(),
        },
        QuickField::SshPort => app.settings.ssh_port.clone(),
        QuickField::Runtime => {
            let rt = app.settings.container_runtime.to_ascii_lowercase();
            if rt.is_empty() {
                "none".into()
            } else {
                rt
            }
        }
        QuickField::Continue => "Review & Confirm Plan".into(),
    }
}

fn field_label(field: QuickField) -> &'static str {
    match field {
        QuickField::AdminUser => "Admin user",
        QuickField::KeyMode => "SSH key source",
        QuickField::SshPubkey => "SSH public key",
        QuickField::SshPort => "SSH port",
        QuickField::Runtime => "Container runtime",
        QuickField::Continue => "Continue",
    }
}

fn field_help(field: QuickField) -> &'static str {
    match field {
        QuickField::AdminUser => {
            "Non-root sudo admin username. Leave empty to install the SSH key for root."
        }
        QuickField::KeyMode => {
            "Paste a key, import the keys already in /root/.ssh/authorized_keys, or skip key setup."
        }
        QuickField::SshPubkey => {
            "One OpenSSH public key (ssh-ed25519 / ssh-rsa / ecdsa-sha2-...). Paste with Ctrl+Shift+V."
        }
        QuickField::SshPort => {
            "SSH listening port. Remember to allow the same port in your provider firewall."
        }
        QuickField::Runtime => {
            "Choose none, Docker CE (official repo), or Podman + official Docker Compose."
        }
        QuickField::Continue => {
            "Review the full execution plan, then confirm to run the selected modules."
        }
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(4)]).split(area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" Quick Setup ", theme::accent()));
    let inner = block.inner(chunks[0]);
    frame.render_widget(block, chunks[0]);

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        "Smart defaults for a fresh VPS. Edit the fields below, then continue to the plan.",
        theme::muted(),
    )));
    lines.push(Line::from(""));
    let width = inner.width.saturating_sub(2) as usize;
    let label_w = 18usize.min(width / 2).max(8);
    for idx in 0..QuickField::ALL.len() {
        let field = QuickField::from_index(idx);
        let selected = app.quick.index == idx;
        let label = format!("{:<label_w$}", field_label(field));
        let value = field_value(app, field);
        let text = if field == QuickField::Continue {
            format!("  {} {}", if selected { "›" } else { " " }, value)
        } else {
            format!(
                "  {} {} : {}",
                if selected { "›" } else { " " },
                label,
                value
            )
        };
        let style = if selected {
            theme::selected()
        } else if field == QuickField::Continue {
            theme::accent()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    if let Some(err) = &app.quick.error {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(format!("  {}", err), theme::err())));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);

    let help = field_help(QuickField::from_index(app.quick.index));
    let help_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::panel())
        .title(Span::styled(" Field help ", theme::bold()));
    let help_inner = help_block.inner(chunks[1]);
    frame.render_widget(help_block, chunks[1]);
    frame.render_widget(
        Paragraph::new(help)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        help_inner,
    );
}
