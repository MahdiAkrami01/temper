// SPDX-License-Identifier: AGPL-3.0-or-later

//! Universal hit map: every clickable region and scrollable pane registers here
//! while drawing, and mouse events are routed back through the same table.

use crate::tui::app::Section;
use ratatui::layout::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggle(self) -> Self {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            SortDir::Asc => "▲",
            SortDir::Desc => "▼",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScrollArea {
    Sidebar,
    System,
    DashboardHw,
    DashboardNet,
    Health,
    About,
    SetupModules,
    SetupTree,
    Services,
    Network,
    Logs,
    ToolsBody,
    UsersAccounts,
    Triage,
    Vpn,
    SyncControls,
    StacksList,
    ContainersList,
    ContainersImages,
    ContainersRuntime,
    Fail2banJails,
    Fail2banIps,
    MacStatus,
    MacList,
    CronList,
    TimersList,
    SshConfig,
    SshLogins,
    PkgUpdates,
    PkgInstalled,
    PkgRepos,
    KernelSysctl,
    KernelModules,
    KernelLimits,
    StorageDisks,
    StorageMounts,
    StorageSwaps,
    NetInterfaces,
    NetRoutes,
    NetArp,
    LogSources,
    Runner,
    Modal,
    PackageList,
    CommandList,
    SelectList,
    ChoiceList,
    PickerList,
    PresetsList,
    ChecklistList,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitAction {
    Noop,
    Section(Section),
    SidebarGroup(&'static str),
    SidebarCollapse,
    SubView(usize),
    LogSourceRow(usize),
    LogSeverity(usize),
    LogToggleLive,
    LogSearch,
    FooterKey(String),
    SelectOption(usize),
    ChoiceOption(usize),
    PickerRow(usize),
    WizardRow(usize),
    WizardCreate,
    StackRow(usize),
    StackActionRow(usize),
    ContainerRow(usize),
    ImageRow(usize),
    RuntimeSettingRow(usize),
    Fail2banJailRow(usize),
    Fail2banConfigRow(usize),
    Fail2banIpRow(usize),
    MacStatusRow(usize),
    MacBooleanRow(usize),
    MacProfileRow(usize),
    MacPortRow(usize),
    MacDenialRow(usize),
    TimerRow(usize),
    SshFieldRow(usize),
    SshLoginRow(usize),
    PkgUpdateRow(usize),
    PkgInstalledRow(usize),
    PkgRepoRow(usize),
    SyncControlRow(usize),
    SysctlRow(usize),
    KernelModuleRow(usize),
    KernelLimitRow(usize),
    MountRow(usize),
    SwapRow(usize),
    IfaceRow(usize),
    RouteRow(usize),
    ArpRow(usize),
    VpnIfaceRow(usize),
    VpnPeerRow(usize),
    WgIfaceWizardRow(usize),
    WgIfaceWizardSave,
    WgPeerWizardRow(usize),
    WgPeerWizardSave,
    AccountRow(usize),
    UserAction(usize),
    SecAuditRow(usize),
    SslRow(usize),
    DnsHostRow(usize),
    DnsFieldRow(usize),
    DnsPresetOption(usize),
    DnsModeOption(usize),
    ProxyRow(usize),
    PresetOption(usize),
    PackageRow(usize),
    PackageAddCustom,
    ChecklistRow(usize),
    CleanupRow(usize),
    RevertRow(usize),
    SetupModule(usize),
    SetupModuleToggle(usize),
    SetupRow(usize),
    CommandRow(usize),
    ServiceRow(usize),
    NetworkRow(usize),
    QuickRow(usize),
    CronRow(usize),
    AuditRow(usize),
    OpenProxyTargets,
    OpenPackages,
    OpenPresets,
    ToggleAbout,
    OpenUpdate,
    SelectTargetUser,
    SortColumn(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitEntry {
    pub rect: Rect,
    pub action: HitAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollRegion {
    pub rect: Rect,
    pub area: ScrollArea,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HitMap {
    hits: Vec<HitEntry>,
    scrolls: Vec<ScrollRegion>,
}

fn contains(rect: Rect, column: u16, row: u16) -> bool {
    column >= rect.x
        && column < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

impl HitMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.hits.clear();
        self.scrolls.clear();
    }

    pub fn add(&mut self, rect: Rect, action: HitAction) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        self.hits.push(HitEntry { rect, action });
    }

    pub fn add_scroll(&mut self, rect: Rect, area: ScrollArea) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        self.scrolls.push(ScrollRegion { rect, area });
    }

    /// Topmost (last registered) clickable action at a terminal cell.
    pub fn hit(&self, column: u16, row: u16) -> Option<&HitAction> {
        self.hits
            .iter()
            .rev()
            .find(|entry| contains(entry.rect, column, row))
            .map(|entry| &entry.action)
    }

    pub fn scroll_area_at(&self, column: u16, row: u16) -> Option<ScrollArea> {
        self.scrolls
            .iter()
            .rev()
            .find(|region| contains(region.rect, column, row))
            .map(|region| region.area)
    }

    /// Route one wheel tick: 3 lines per tick, positive = down.
    pub fn route_wheel(&self, column: u16, row: u16, down: bool) -> Option<(ScrollArea, isize)> {
        let area = self.scroll_area_at(column, row)?;
        Some((area, if down { 3 } else { -3 }))
    }

    /// Clamp a scroll offset after applying a signed delta.
    pub fn scroll_delta(value: usize, delta: isize, max: usize) -> usize {
        if delta >= 0 {
            value.saturating_add(delta as usize).min(max)
        } else {
            value.saturating_sub(delta.unsigned_abs())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_testing_respects_rect_bounds_and_topmost_order() {
        let mut map = HitMap::new();
        map.add(Rect::new(0, 0, 10, 2), HitAction::FooterKey("base".into()));
        map.add(Rect::new(2, 1, 4, 1), HitAction::Section(Section::Setup));
        assert_eq!(map.hit(0, 0), Some(&HitAction::FooterKey("base".into())));
        assert_eq!(map.hit(2, 1), Some(&HitAction::Section(Section::Setup)));
        assert_eq!(map.hit(6, 1), Some(&HitAction::FooterKey("base".into())));
        assert_eq!(map.hit(10, 0), None);
        assert_eq!(map.hit(0, 2), None);
    }

    #[test]
    fn wheel_routes_by_cursor_position_and_uses_three_line_ticks() {
        let mut map = HitMap::new();
        map.add_scroll(Rect::new(0, 0, 24, 20), ScrollArea::Sidebar);
        map.add_scroll(Rect::new(24, 0, 60, 20), ScrollArea::SetupTree);
        assert_eq!(map.route_wheel(5, 5, true), Some((ScrollArea::Sidebar, 3)));
        assert_eq!(
            map.route_wheel(40, 5, false),
            Some((ScrollArea::SetupTree, -3))
        );
        assert_eq!(map.route_wheel(100, 100, true), None);
    }

    #[test]
    fn scroll_delta_clamps_to_bounds() {
        assert_eq!(HitMap::scroll_delta(0, -3, 10), 0);
        assert_eq!(HitMap::scroll_delta(9, 3, 10), 10);
        assert_eq!(HitMap::scroll_delta(5, 3, 10), 8);
        assert_eq!(HitMap::scroll_delta(5, -3, 10), 2);
        assert_eq!(HitMap::scroll_delta(1, 3, 0), 0);
    }
}
