// SPDX-License-Identifier: AGPL-3.0-or-later

//! Grouped package checklist backing the Setup tab's package picker.
//! The stored value is still the same comma-separated `TEMPER_PACKAGES`
//! string, so existing env vars and saved config files keep working.

use crate::sys::cmd::have;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageItem {
    pub name: &'static str,
    pub label: &'static str,
    pub binary: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageGroup {
    pub title: &'static str,
    pub items: &'static [PackageItem],
}

impl PackageGroup {
    pub fn selected_count(&self, selected: &BTreeSet<String>) -> usize {
        self.items
            .iter()
            .filter(|i| selected.contains(i.name))
            .count()
    }
}

pub const GROUPS: &[PackageGroup] = &[
    PackageGroup {
        title: "Core & Transfer",
        items: &[
            PackageItem {
                name: "curl",
                label: "curl (HTTP client)",
                binary: "curl",
            },
            PackageItem {
                name: "wget",
                label: "wget",
                binary: "wget",
            },
            PackageItem {
                name: "git",
                label: "git",
                binary: "git",
            },
            PackageItem {
                name: "rsync",
                label: "rsync",
                binary: "rsync",
            },
            PackageItem {
                name: "unzip",
                label: "unzip",
                binary: "unzip",
            },
            PackageItem {
                name: "ca-certificates",
                label: "ca-certificates",
                binary: "update-ca-certificates",
            },
            PackageItem {
                name: "gnupg",
                label: "gnupg",
                binary: "gpg",
            },
            PackageItem {
                name: "iproute2",
                label: "iproute2",
                binary: "ip",
            },
            PackageItem {
                name: "zstd",
                label: "zstd",
                binary: "zstd",
            },
        ],
    },
    PackageGroup {
        title: "Monitoring & Diagnostics",
        items: &[
            PackageItem {
                name: "htop",
                label: "htop",
                binary: "htop",
            },
            PackageItem {
                name: "btop",
                label: "btop (optional)",
                binary: "btop",
            },
            PackageItem {
                name: "ncdu",
                label: "ncdu (disk usage)",
                binary: "ncdu",
            },
            PackageItem {
                name: "mtr",
                label: "mtr (trace route)",
                binary: "mtr",
            },
            PackageItem {
                name: "dnsutils",
                label: "dnsutils (dig/nslookup)",
                binary: "dig",
            },
            PackageItem {
                name: "lsof",
                label: "lsof",
                binary: "lsof",
            },
            PackageItem {
                name: "tcpdump",
                label: "tcpdump",
                binary: "tcpdump",
            },
            PackageItem {
                name: "jq",
                label: "jq",
                binary: "jq",
            },
        ],
    },
    PackageGroup {
        title: "Shell & Editors",
        items: &[
            PackageItem {
                name: "tmux",
                label: "tmux",
                binary: "tmux",
            },
            PackageItem {
                name: "vim",
                label: "vim",
                binary: "vim",
            },
            PackageItem {
                name: "nano",
                label: "nano",
                binary: "nano",
            },
            PackageItem {
                name: "tree",
                label: "tree",
                binary: "tree",
            },
            PackageItem {
                name: "less",
                label: "less",
                binary: "less",
            },
            PackageItem {
                name: "lsd",
                label: "Modern ls replacement",
                binary: "lsd",
            },
        ],
    },
];

/// Every known item in display order.
pub fn all_items() -> Vec<&'static PackageItem> {
    GROUPS.iter().flat_map(|g| g.items.iter()).collect()
}

pub fn is_known(name: &str) -> bool {
    all_items().iter().any(|i| i.name == name)
}

pub fn parse_selected(csv: &str) -> BTreeSet<String> {
    csv.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Serialise the selection back to a comma list: known entries in display
/// order first, then any custom (unknown) entries in their original order.
pub fn sync_to_csv(selected: &BTreeSet<String>, original: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for item in all_items() {
        if selected.contains(item.name) {
            out.push(item.name.to_string());
        }
    }
    for token in original.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !is_known(token) && selected.contains(token) && !out.iter().any(|o| o == token) {
            out.push(token.to_string());
        }
    }
    out.join(",")
}

/// Which of the known packages have their binary on PATH right now.
#[allow(dead_code)]
pub fn installed_known(selected: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for item in all_items() {
        if selected.contains(item.name) && have(item.binary) {
            out.insert(item.name.to_string());
        }
    }
    out
}

/// Number of known packages currently installed, for the Setup summary line.
#[allow(dead_code)]
pub fn installed_count(selected: &BTreeSet<String>) -> usize {
    all_items()
        .iter()
        .filter(|i| selected.contains(i.name) && have(i.binary))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_packages_all_belong_to_a_group() {
        let defaults = "curl,wget,git,jq,tmux,htop,btop,ncdu,mtr,rsync,unzip,ca-certificates,gnupg,dnsutils,iproute2,zstd,lsof,tcpdump";
        for name in defaults.split(',') {
            assert!(is_known(name), "{} missing from checklist", name);
        }
        assert_eq!(parse_selected(defaults).len(), 18);
    }

    #[test]
    fn lsd_is_a_regular_checklist_item() {
        let item = all_items()
            .into_iter()
            .find(|i| i.name == "lsd")
            .expect("lsd missing from the package checklist");
        assert_eq!(item.binary, "lsd");
        assert_eq!(item.label, "Modern ls replacement");
        assert!(is_known("lsd"));
        assert!(parse_selected("curl,lsd").contains("lsd"));
    }

    #[test]
    fn checklist_roundtrips_and_preserves_custom_entries() {
        let original = "custom-tool,curl,jq";
        let mut selected = parse_selected(original);
        assert!(selected.contains("curl"));
        assert!(selected.contains("jq"));
        assert!(selected.contains("custom-tool"));
        // add vim, drop jq
        selected.insert("vim".into());
        selected.remove("jq");
        let csv = sync_to_csv(&selected, original);
        assert!(csv.contains("curl"));
        assert!(csv.contains("vim"));
        assert!(csv.contains("custom-tool"));
        assert!(!csv.contains("jq"));
        // a second roundtrip is stable
        let again = sync_to_csv(&parse_selected(&csv), &csv);
        assert_eq!(csv, again);
    }

    #[test]
    fn known_order_is_stable_and_groups_are_distinct() {
        let mut names = BTreeSet::new();
        for g in GROUPS {
            assert!(!g.items.is_empty());
            for i in g.items {
                assert!(names.insert(i.name), "duplicate package {}", i.name);
                assert!(!i.binary.is_empty());
            }
        }
    }

    #[test]
    fn removing_everything_yields_empty_string() {
        let selected = BTreeSet::new();
        assert_eq!(sync_to_csv(&selected, "curl,jq,weird"), "");
    }
}
