# A2A STATE — Rolling Snapshot

- Repo kind: legacy
- Stack: rust
- Canonical VERIFY: `cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings && shellcheck -s sh scripts/run.sh scripts/test-safe.sh && sh scripts/test-safe.sh`
- HEAD: `0e6cf6a` (`main`)
- Version: `v0.6.0-pre.24`

## Goal & Stack

`temper` is a focused Linux Server Configuration Manager & VPS Provisioner
covering settings, security, networking, services, packages, storage and
containers with real CRUD, safe guards, confirmation and audit.

- Rust + Ratatui TUI + CLI.
- Single static Linux musl binary (`amd64` & `arm64`).
- Debian/Ubuntu (`apt`) and RHEL/Rocky/Alma/Fedora (`dnf`).
- License: GNU AGPLv3 (`AGPL-3.0-or-later`).
- Pre-1.0 `0.x` SemVer; `1.0.0` promotion is gated on explicit Product Owner
  approval.

## Active Key Decisions

- `.a2a/RULES.md` is the canonical Zero-Ops workflow and permanent red-lines
  contract; it takes precedence over any workflow detail elsewhere.
- `AGENTS.md` governs architecture, UI/UX standards and roadmap.
- `TEMPER_TARGET_USER` (legacy alias `TEMPER_ADMIN_USER`) scopes all
  user-specific state, config and commands to the global target account.
- `a2a checkpoint` refreshes this file; `a2a s` starts a fresh Leader chat
  from the rolling snapshot.
- Routine local commits (Gitmoji Conventional Commits) may run autonomously
  for audited pending work.
- Explicit PO approval is required for remote push, tags, GitHub releases,
  `1.0.0` promotion, architectural or breaking changes, destructive actions,
  security/license changes and ambiguous trade-offs.

## Current Baseline & Recent Changes

Current baseline: test isolation pass landed on `main` (working tree clean
apart from this state refresh). Last 4 commits:

- `fe65016` — prevent unit tests from spawning live host commands.
- `3b8ee14` — evaluate `secaudit` checks purely without spawning host
  commands.
- `aefb7db` — eliminate remaining live host subprocesses in dry-run and unit
  tests.
- `0e6cf6a` — add trapped-PATH test harness (`scripts/test-safe.sh`), TUI
  spawn guards and fix remaining host leaks.

## Files in Play

- `src/tui/app.rs`, `src/tui/mod.rs`
- `src/secaudit.rs`
- `src/sys/{mod.rs,pkg.rs,files.rs}`
- `src/firewall.rs`, `src/sshcfg.rs`
- `src/modules/{security,proxy,ssh}.rs`
- `src/kernel.rs`, `src/mac.rs`, `src/vpn.rs`, `src/netcfg.rs`
- `scripts/test-safe.sh`
- `AGENTS.md`
- `.github/workflows/{ci.yml,release.yml}`

## Open Issues & Next Steps

- Monitor the `v0.6.0-pre.24` GitHub release workflow.
- Continue post-`pre.24` work in a fresh Leader chat via `a2a s`.
- Keep `1.0.0` promotion gated on explicit PO approval.
