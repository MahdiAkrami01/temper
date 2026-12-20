// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ConfigFile};
use ratatui::layout::Rect;
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.state_sub {
        0 | 1 => {
            app.config_view.file = if app.state_sub == 0 {
                ConfigFile::Config
            } else {
                ConfigFile::Manifest
            };
            crate::tui::views::config::render(frame, area, app);
        }
        _ => crate::tui::views::tools::render_audit(frame, area, app),
    }
}
