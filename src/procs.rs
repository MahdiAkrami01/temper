// SPDX-License-Identifier: AGPL-3.0-or-later

//! Minimal process guards shared by the port map and other destructive
//! actions. Process monitoring itself belongs to `htop`/`btop`, not temper.

/// Hard guard before signalling a process from the UI.
pub fn guard_kill(pid: u32, command: &str) -> Result<(), String> {
    if pid == 0 {
        return Err("no process is attached to this port".into());
    }
    if pid == 1 {
        return Err("refusing to signal PID 1 (init)".into());
    }
    if pid == std::process::id() {
        return Err("refusing to signal the temper process itself".into());
    }
    let trimmed = command.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return Err("refusing to signal a kernel thread".into());
    }
    let lower = command.to_ascii_lowercase();
    if lower.contains("sshd") {
        return Err("refusing to signal sshd: it can lock you out of the server".into());
    }
    Ok(())
}

pub fn send_signal(pid: u32, sig: i32) -> std::io::Result<()> {
    if pid <= 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal pid 1",
        ));
    }
    if pid == std::process::id() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal temper's own process",
        ));
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_guard_refuses_pid_one_and_self() {
        assert!(send_signal(0, 0).is_err());
        assert!(send_signal(1, 0).is_err());
        // Signal 0 only checks for existence; our own pid is still refused
        // before any syscall so temper can never kill itself from its UI.
        assert!(send_signal(std::process::id(), 0).is_err());
    }

    #[test]
    fn kill_guard_refuses_init_self_kernel_threads_and_sshd() {
        assert!(guard_kill(1, "systemd").is_err());
        assert!(guard_kill(std::process::id(), "temper").is_err());
        assert!(guard_kill(42, "[kworker/0:1]").is_err());
        assert!(guard_kill(42, "sshd-session").is_err());
        assert!(guard_kill(0, "nginx").is_err());
        assert!(guard_kill(42, "nginx").is_ok());
    }
}
