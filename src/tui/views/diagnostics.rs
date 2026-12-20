// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use ratatui::layout::Rect;
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.diagnostics_sub {
        0 => crate::tui::views::health::render(frame, area, app),
        1 => crate::tui::views::triage::render(frame, area, app),
        _ => crate::tui::views::tools::render_vps(frame, area, app),
    }
}
