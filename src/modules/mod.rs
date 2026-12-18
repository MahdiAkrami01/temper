// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod containers;
pub mod memory;
pub mod packages;
pub mod proxy;
pub mod security;
pub mod ssh;
pub mod system;
pub mod systemd;
pub mod tuned;

use crate::sys::{hostname, kernel_release, module_labels, Ctx, MODULE_ORDER};
use anyhow::anyhow;
use std::time::Instant;

pub fn label(module: &str) -> &'static str {
    module_labels()
        .get(module)
        .copied()
        .unwrap_or("Unknown module")
}

/// The `tuned` module uses the selected-module set only during a dry run to decide
/// whether a ZRAM-only swappiness assumption is safe. Keep the decision explicit.
pub fn module_summary(ctx: &Ctx, module: &str) -> String {
    match module {
        "proxy" => proxy::summary(&ctx.settings, ctx.proxy_disabled_for_run),
        "system" => system::summary(ctx),
        "packages" => packages::summary(ctx),
        "memory" => memory::summary(ctx),
        "tuned" => tuned::summary(&ctx.settings, &ctx.env.virt_label()),
        "systemd" => systemd::summary(&ctx.settings),
        "ssh" => ssh::summary(&ctx.settings),
        "security" => security::summary(&ctx.settings, &ctx.ssh_port_effective, &ctx.env.os_family),
        "containers" => containers::summary(&ctx.settings, &ctx.compose_bin_effective),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ModuleOutcome {
    pub module: String,
    pub ok: bool,
    pub elapsed_ms: u128,
    pub error: Option<String>,
}

/// Run each selected module in order, continuing past failures. Returns the
/// outcomes and whether everything succeeded.
pub fn run_selected(
    ctx: &mut Ctx,
    selected: &[String],
    mut on_start: impl FnMut(usize, usize, &str),
    mut on_finish: impl FnMut(usize, bool, u128),
) -> (Vec<ModuleOutcome>, bool) {
    let mut outcomes = Vec::new();
    let total = selected.len();
    for (idx, module) in selected.iter().enumerate() {
        on_start(idx + 1, total, module);
        ctx.log.section(&format!(
            "[{}/{}] {}: {}",
            idx + 1,
            total,
            module,
            label(module)
        ));
        let started = Instant::now();
        let selected_memory = selected.iter().any(|m| m == "memory");
        ctx.current_module = Some(module.clone());
        let result = match module.as_str() {
            "proxy" => proxy::run(ctx),
            "system" => system::run(ctx),
            "packages" => packages::run(ctx),
            "memory" => memory::run(ctx),
            "tuned" => tuned::run(ctx, selected_memory),
            "systemd" => systemd::run(ctx),
            "ssh" => ssh::run(ctx),
            "security" => security::run(ctx),
            "containers" => containers::run(ctx),
            other => Err(anyhow!("Unknown module: {}", other)),
        };
        let ms = started.elapsed().as_millis();
        let ok = result.is_ok();
        let error = result.err().map(|e| e.to_string());
        ctx.current_module = None;
        if ok {
            ctx.mark_module_applied(module);
        }
        if let Err(e) = ctx.save_manifest() {
            ctx.log.warn(&format!("Could not update manifest: {}", e));
        }
        if ok {
            ctx.log
                .ok(&format!("Module '{}' done in {}s", module, ms / 1000));
        } else {
            let msg = error.clone().unwrap_or_else(|| "failed".into());
            ctx.log.error(&format!(
                "Module '{}' failed after {}s: {}",
                module,
                ms / 1000,
                msg
            ));
        }
        on_finish(idx + 1, ok, ms);
        outcomes.push(ModuleOutcome {
            module: module.clone(),
            ok,
            elapsed_ms: ms,
            error,
        });
    }
    let all_ok = outcomes.iter().all(|o| o.ok);
    (outcomes, all_ok)
}

pub fn valid_selection(selected: &[String]) -> Vec<String> {
    MODULE_ORDER
        .iter()
        .filter(|m| selected.iter().any(|s| s == **m))
        .map(|m| m.to_string())
        .collect()
}

/// Human-readable execution plan for the selected modules.
pub fn plan_summary(ctx: &Ctx, selected: &[String]) -> String {
    let env = &ctx.env;
    let os = if !env.os_pretty_name.is_empty() {
        env.os_pretty_name.clone()
    } else if !env.os_name.is_empty() {
        format!("{} {}", env.os_name, env.os_version_id)
    } else {
        format!("{} {}", env.os_id, env.os_version_id)
    };
    let log_file = ctx
        .log_file_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(none)".to_string());
    let mut out = format!(
        "OS: {} | family={} | pkg={} | kernel={} | arch={}\n",
        os,
        env.os_family,
        if env.pkg_mgr.is_empty() {
            "unknown"
        } else {
            &env.pkg_mgr
        },
        kernel_release(),
        env.arch
    );
    out.push_str(&format!(
        "Virtualization: {} | hostname: {}\n",
        env.virt_label(),
        hostname()
    ));
    out.push_str(&format!("Log file: {}\n", log_file));
    out.push_str(&format!(
        "Backup directory: {}\n\n",
        ctx.backup_root.display()
    ));
    for m in MODULE_ORDER {
        if selected.iter().any(|s| s == m) {
            out.push_str(&format!("[x] {}: {}\n", m, label(m)));
            let s = module_summary(ctx, m);
            if !s.is_empty() {
                out.push_str(&s);
                if !s.ends_with('\n') {
                    out.push('\n');
                }
            }
        } else {
            out.push_str(&format!("[ ] {}: skipped\n", m));
        }
    }
    out
}
