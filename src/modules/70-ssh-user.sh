# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 70-ssh-user.sh - non-root admin user, sudoers, SSH keys, SSH hardening
#
# Security model:
#   - No SSH keys are hardcoded in temper and no GitHub .keys lookup exists.
#   - Keys come only from explicit user input (TUI / env / file / opt-in URL).
#   - Anti-lockout: PasswordAuthentication=no or PermitRootLogin=no is refused
#     unless a verified key / usable login exists for an accessible user.
# ---------------------------------------------------------------------------

SSHD_BIN=""
SSH_ROOT_KEY_COUNT=0
SSH_ADMIN_KEY_COUNT=0
SSH_ADMIN_HAS_PASSWORD=0

ssh_detect_binary() {
  if have sshd; then
    SSHD_BIN="sshd"
  elif [ -x /usr/sbin/sshd ]; then
    SSHD_BIN="/usr/sbin/sshd"
  else
    SSHD_BIN=""
  fi
}

ensure_openssh_installed() {
  local -a pkgs=()
  ssh_detect_binary
  if [ -z "$SSHD_BIN" ]; then
    if [ "$OS_FAMILY" = "debian" ]; then
      pkgs+=(openssh-server openssh-client)
    else
      pkgs+=(openssh-server openssh-clients)
    fi
  elif ! have ssh-keygen; then
    if [ "$OS_FAMILY" = "debian" ]; then
      pkgs+=(openssh-client)
    else
      pkgs+=(openssh-clients)
    fi
  fi
  if [ "${#pkgs[@]}" -gt 0 ]; then
    pm_refresh_once || return 1
    if ! pm_install "${pkgs[@]}"; then
      log_error "Could not install OpenSSH packages: ${pkgs[*]}"
      return 1
    fi
    ssh_detect_binary
  fi
  return 0
}

user_exists() {
  id -u "$1" >/dev/null 2>&1
}

user_home() {
  local home=""
  home=$(getent passwd "$1" 2>/dev/null | cut -d: -f6 || true)
  [ -n "$home" ] || return 1
  printf '%s' "$home"
}

# --- Admin user & sudo ------------------------------------------------------
resolve_sudo_group() {
  local g="${TEMPER_SUDO_GROUP:-auto}"
  if [ "$g" = "auto" ] || [ -z "$g" ]; then
    if [ "$OS_FAMILY" = "debian" ]; then
      g="sudo"
    else
      g="wheel"
    fi
  fi
  printf '%s' "$g"
}

ensure_admin_user() {
  local user="${TEMPER_ADMIN_USER:-}"
  if [ -z "$user" ]; then
    log_info "No admin user configured (TEMPER_ADMIN_USER is empty) - skipping user creation"
    return 0
  fi
  if [ "$user" = "root" ]; then
    log_error "TEMPER_ADMIN_USER must be a non-root username"
    return 1
  fi
  if [[ ! "$user" =~ ^[A-Za-z_][A-Za-z0-9_-]{0,31}$ ]]; then
    log_error "Invalid TEMPER_ADMIN_USER '${user}'"
    return 1
  fi
  local group
  group=$(resolve_sudo_group)

  if ! pkg_is_installed sudo; then
    pm_refresh_once || return 1
    if ! pm_install sudo; then
      log_error "Could not install sudo"
      return 1
    fi
  fi
  if ! getent group "$group" >/dev/null 2>&1; then
    if is_dry_run; then
      log_info "[dry-run] would create group ${group}"
    else
      run_cmd "Create group ${group}" groupadd "$group" || return 1
    fi
  fi

  if user_exists "$user"; then
    log_info "Admin user '${user}' already exists; ensuring group membership, password and sudoers"
  elif is_dry_run; then
    log_info "[dry-run] would create admin user '${user}' (home directory, /bin/bash, group ${group})"
  else
    run_cmd "Create admin user ${user}" useradd --create-home --shell /bin/bash --groups "$group" "$user" || return 1
    log_ok "Created admin user '${user}'"
  fi

  if ! is_dry_run && user_exists "$user"; then
    if ! id -nG "$user" 2>/dev/null | tr ' ' '\n' | grep -Fxq "$group"; then
      run_cmd "Add ${user} to group ${group}" usermod -aG "$group" "$user" || return 1
    fi
  fi

  if [ -n "${TEMPER_ADMIN_PASSWORD:-}" ]; then
    if is_dry_run; then
      log_info "[dry-run] would set the password for '${user}' from TEMPER_ADMIN_PASSWORD"
    else
      if ! printf '%s:%s\n' "$user" "$TEMPER_ADMIN_PASSWORD" | chpasswd >>"$LOG_FILE" 2>&1; then
        log_error "Failed to set password for '${user}'"
        return 1
      fi
      log_ok "Password set for '${user}'"
    fi
  else
    log_info "No password supplied for '${user}' - use SSH key login or set one later with: passwd ${user}"
  fi

  local sudoers="/etc/sudoers.d/90-temper-${user}"
  local rule="" tmp
  if is_true "$TEMPER_SUDO_NOPASSWD"; then
    rule="${user} ALL=(ALL:ALL) NOPASSWD: ALL"
  else
    rule="${user} ALL=(ALL:ALL) ALL"
  fi
  tmp=$(mktemp "${TEMPER_TMPDIR}/sudoers.XXXXXX")
  printf '# Managed by temper - sudo rule for %s\n%s\n' "$user" "$rule" >"$tmp"
  write_config_file "$sudoers" 0440 <"$tmp"
  rm -f "$tmp"
  if ! is_dry_run; then
    if ! visudo -cf "$sudoers" >>"$LOG_FILE" 2>&1; then
      log_error "visudo validation failed for ${sudoers}; removing the file"
      rm -f "$sudoers"
      return 1
    fi
    chmod 0440 "$sudoers"
  fi
  log_ok "Sudo rule configured: ${sudoers} ($(if is_true "$TEMPER_SUDO_NOPASSWD"; then printf 'NOPASSWD'; else printf 'password required'; fi))"
  ADMIN_USER_EFFECTIVE="$user"
  return 0
}

# --- SSH keys ---------------------------------------------------------------
ssh_key_line_valid() {
  local line="$1"
  case "$line" in
    '' | '#'*) return 1 ;;
  esac
  if ! have ssh-keygen; then
    if is_dry_run; then
      return 0
    fi
    return 1
  fi
  local keyfile candidate
  keyfile=$(mktemp "${TEMPER_TMPDIR}/keycheck.XXXXXX")
  candidate="$line"
  printf '%s\n' "$candidate" >"$keyfile"
  if ! ssh-keygen -l -f "$keyfile" >/dev/null 2>&1; then
    candidate=$(printf '%s\n' "$line" | sed -n 's/.*\(ssh-rsa[[:space:]][A-Za-z0-9+/=]*\|ssh-ed25519[[:space:]][A-Za-z0-9+/=]*\|ssh-dss[[:space:]][A-Za-z0-9+/=]*\|ecdsa-sha2-[a-z0-9]*[[:space:]][A-Za-z0-9+/=]*\|sk-[A-Za-z0-9@.-]*[[:space:]][A-Za-z0-9+/=]*\).*/\1/p' | head -n 1 || true)
    if [ -z "$candidate" ]; then
      rm -f "$keyfile"
      return 1
    fi
    printf '%s\n' "$candidate" >"$keyfile"
    if ! ssh-keygen -l -f "$keyfile" >/dev/null 2>&1; then
      rm -f "$keyfile"
      return 1
    fi
  fi
  rm -f "$keyfile"
  return 0
}

ssh_count_valid_keys_in_file() {
  local file="$1"
  local line count=0
  if [ ! -r "$file" ]; then
    printf '0'
    return 0
  fi
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      '' | '#'*) continue ;;
    esac
    if ssh_key_line_valid "$line"; then
      count=$((count + 1))
    fi
  done <"$file"
  printf '%s' "$count"
}

# Append valid, non-duplicate key lines from <src> into <out>; echo count added.
ssh_collect_keyfile() {
  local src="$1"
  local out="$2"
  local line added=0
  if [ ! -r "$src" ]; then
    printf '0'
    return 0
  fi
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      '' | '#'*) continue ;;
    esac
    if ! ssh_key_line_valid "$line"; then
      continue
    fi
    if [ -f "$out" ] && grep -Fxq -- "$line" "$out" 2>/dev/null; then
      continue
    fi
    printf '%s\n' "$line" >>"$out"
    added=$((added + 1))
  done <"$src"
  printf '%s' "$added"
}

ssh_gather_keys() {
  local dir="$1"
  local out="$dir/collected.keys"
  local total=0 n=0 tmp=""
  : >"$out"

  if [ -n "${TEMPER_SSH_PUBKEY:-}" ]; then
    tmp="$dir/src-pubkey"
    printf '%s\n' "$TEMPER_SSH_PUBKEY" >"$tmp"
    n=$(ssh_collect_keyfile "$tmp" "$out")
    if [ "$n" -eq 0 ]; then
      log_warn "TEMPER_SSH_PUBKEY contained no valid OpenSSH public key"
    fi
    total=$((total + n))
    rm -f "$tmp"
  fi

  if [ -n "${TEMPER_SSH_KEY_FILE:-}" ]; then
    if [ -r "$TEMPER_SSH_KEY_FILE" ]; then
      n=$(ssh_collect_keyfile "$TEMPER_SSH_KEY_FILE" "$out")
      if [ "$n" -eq 0 ]; then
        log_warn "TEMPER_SSH_KEY_FILE contained no valid OpenSSH public key: ${TEMPER_SSH_KEY_FILE}"
      fi
      total=$((total + n))
    else
      log_warn "TEMPER_SSH_KEY_FILE is not readable: ${TEMPER_SSH_KEY_FILE}"
    fi
  fi

  if [ -n "${TEMPER_SSH_KEY_URL:-}" ]; then
    if [[ "$TEMPER_SSH_KEY_URL" =~ ^https?:// ]]; then
      if is_dry_run; then
        log_info "[dry-run] would fetch SSH public key(s) once from ${TEMPER_SSH_KEY_URL}"
      else
        tmp="$dir/src-url"
        if download_file "$TEMPER_SSH_KEY_URL" "$tmp"; then
          n=$(ssh_collect_keyfile "$tmp" "$out")
          if [ "$n" -eq 0 ]; then
            log_warn "URL did not return a valid OpenSSH public key: ${TEMPER_SSH_KEY_URL}"
          fi
          total=$((total + n))
        else
          log_warn "Could not fetch SSH public key from ${TEMPER_SSH_KEY_URL}"
        fi
        rm -f "$tmp"
      fi
    else
      log_warn "TEMPER_SSH_KEY_URL must start with http:// or https:// - ignoring"
    fi
  fi

  if is_true "${TEMPER_SSH_IMPORT_ROOT_KEYS:-0}"; then
    if [ -r /root/.ssh/authorized_keys ]; then
      n=$(ssh_collect_keyfile /root/.ssh/authorized_keys "$out")
      if [ "$n" -eq 0 ]; then
        log_warn "/root/.ssh/authorized_keys contains no valid OpenSSH public key"
      fi
      total=$((total + n))
    else
      log_warn "Cannot import /root/.ssh/authorized_keys (missing or unreadable)"
    fi
  fi

  printf '%s' "$total"
}

ssh_install_keys() {
  local target=""
  if [ -n "${TEMPER_SSH_KEY_TARGET_USER:-}" ]; then
    target="$TEMPER_SSH_KEY_TARGET_USER"
  elif [ -n "$ADMIN_USER_EFFECTIVE" ]; then
    target="$ADMIN_USER_EFFECTIVE"
  else
    target="root"
  fi
  if [ "$target" != "root" ] && ! user_exists "$target" && ! is_dry_run; then
    log_warn "SSH key target user '${target}' does not exist; keys were not installed"
    return 0
  fi

  local dir count
  dir=$(mktemp -d "${TEMPER_TMPDIR}/sshkeys.XXXXXX")
  count=$(ssh_gather_keys "$dir")
  INSTALLED_KEY_TARGET="$target"
  INSTALLED_KEY_COUNT="$count"

  if [ "$count" -eq 0 ]; then
    log_info "No SSH public keys provided or imported"
    rm -rf "$dir"
    return 0
  fi
  if is_dry_run; then
    log_info "[dry-run] would install ${count} verified SSH public key(s) for user '${target}' (authorized_keys 0600, .ssh 0700)"
    rm -rf "$dir"
    return 0
  fi

  local home group sshdir auth tmp added=0 line
  home=$(user_home "$target") || {
    log_error "Cannot resolve home directory for user '${target}'"
    rm -rf "$dir"
    return 1
  }
  group=$(id -gn "$target" 2>/dev/null || printf '%s' "$target")
  sshdir="${home}/.ssh"
  auth="${sshdir}/authorized_keys"
  mkdir -p "$sshdir"
  chmod 0700 "$sshdir"
  chown "${target}:${group}" "$sshdir" 2>/dev/null || true

  tmp=$(mktemp "${TEMPER_TMPDIR}/authkeys.XXXXXX")
  if [ -f "$auth" ]; then
    cat "$auth" >"$tmp"
  fi
  if [ -s "$tmp" ] && [ "$(tail -c 1 "$tmp" | wc -l)" -eq 0 ]; then
    printf '\n' >>"$tmp"
  fi
  while IFS= read -r line || [ -n "$line" ]; do
    [ -n "$line" ] || continue
    if ! grep -Fxq -- "$line" "$tmp" 2>/dev/null; then
      printf '%s\n' "$line" >>"$tmp"
      added=$((added + 1))
    fi
  done <"$dir/collected.keys"
  if [ "$added" -gt 0 ] || [ ! -f "$auth" ]; then
    write_config_file "$auth" 0600 <"$tmp"
    chown "${target}:${group}" "$auth" 2>/dev/null || true
    selinux_relabel_path "$auth"
  fi
  rm -f "$tmp"
  rm -rf "$dir"
  log_ok "Installed ${added} new SSH public key(s) for '${target}' (valid keys collected: ${count})"
  return 0
}

ssh_evaluate_access_state() {
  SSH_ROOT_KEY_COUNT=0
  SSH_ADMIN_KEY_COUNT=0
  SSH_ADMIN_HAS_PASSWORD=0

  local root_home="" auth=""
  root_home=$(user_home root 2>/dev/null || printf '/root')
  SSH_ROOT_KEY_COUNT=$(ssh_count_valid_keys_in_file "${root_home}/.ssh/authorized_keys")

  if [ -n "$ADMIN_USER_EFFECTIVE" ] && user_exists "$ADMIN_USER_EFFECTIVE"; then
    local admin_home=""
    admin_home=$(user_home "$ADMIN_USER_EFFECTIVE") || admin_home=""
    if [ -n "$admin_home" ]; then
      SSH_ADMIN_KEY_COUNT=$(ssh_count_valid_keys_in_file "${admin_home}/.ssh/authorized_keys")
    fi
    if [ "$SSH_ADMIN_HAS_PASSWORD" -eq 0 ] && have passwd; then
      local st=""
      st=$(passwd -S "$ADMIN_USER_EFFECTIVE" 2>/dev/null | awk '{print $2}' || true)
      case "$st" in
        P | PS) SSH_ADMIN_HAS_PASSWORD=1 ;;
      esac
    fi
  fi

  if is_dry_run; then
    if [ -n "$ADMIN_USER_EFFECTIVE" ] && [ -n "${TEMPER_ADMIN_PASSWORD:-}" ]; then
      SSH_ADMIN_HAS_PASSWORD=1
    fi
    if [ "$INSTALLED_KEY_COUNT" -gt 0 ]; then
      if [ "$INSTALLED_KEY_TARGET" = "root" ]; then
        SSH_ROOT_KEY_COUNT=$((SSH_ROOT_KEY_COUNT + INSTALLED_KEY_COUNT))
      elif [ -n "$ADMIN_USER_EFFECTIVE" ] && [ "$INSTALLED_KEY_TARGET" = "$ADMIN_USER_EFFECTIVE" ]; then
        SSH_ADMIN_KEY_COUNT=$((SSH_ADMIN_KEY_COUNT + INSTALLED_KEY_COUNT))
      fi
    fi
  fi
  return 0
}

# --- SSH hardening ----------------------------------------------------------
ssh_rollback_configs() {
  if is_dry_run; then
    return 0
  fi
  log_warn "Restoring SSH configuration from ${BACKUP_ROOT}"
  restore_from_backup "/etc/ssh/sshd_config.d/99-temper-hardening.conf"
  restore_from_backup "/etc/systemd/system/ssh.socket.d/listen.conf"
  restore_from_backup "/etc/ssh/sshd_config"
  return 0
}

ssh_ensure_main_include() {
  local main="/etc/ssh/sshd_config"
  if [ ! -f "$main" ]; then
    log_warn "${main} not found; cannot verify the drop-in Include directive"
    return 0
  fi
  if awk '
    /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
    {
      seen++
      if ($0 ~ /^[[:space:]]*Include[[:space:]]+\/etc\/ssh\/sshd_config\.d\/\*\.conf/) {
        if (seen <= 2) { ok = 1 }
        exit
      }
      if (seen >= 2) { exit }
    }
    END { exit(ok ? 0 : 1) }
  ' "$main"; then
    return 0
  fi
  log_info "Ensuring ${main} includes /etc/ssh/sshd_config.d/*.conf before other directives"
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/sshdmain.XXXXXX")
  {
    printf 'Include /etc/ssh/sshd_config.d/*.conf\n'
    cat "$main"
  } >"$tmp"
  write_config_file "$main" 0600 <"$tmp"
  rm -f "$tmp"
  return 0
}

ssh_write_dropin() {
  local pw_auth="$1"
  local root_login="$2"
  write_config_file "/etc/ssh/sshd_config.d/99-temper-hardening.conf" 0644 <<EOF
# Managed by temper - SSH hardening
Port ${SSH_PORT_EFFECTIVE}
PermitRootLogin ${root_login}
PasswordAuthentication ${pw_auth}
PubkeyAuthentication yes
KbdInteractiveAuthentication no
PermitEmptyPasswords ${TEMPER_SSH_PERMIT_EMPTY_PASSWORDS}
AllowTcpForwarding ${TEMPER_SSH_ALLOW_TCP_FORWARDING}
AllowAgentForwarding ${TEMPER_SSH_ALLOW_AGENT_FORWARDING}
X11Forwarding ${TEMPER_SSH_X11_FORWARDING}
MaxAuthTries ${TEMPER_SSH_MAX_AUTH_TRIES}
LoginGraceTime ${TEMPER_SSH_LOGIN_GRACE_TIME}
ClientAliveInterval ${TEMPER_SSH_CLIENT_ALIVE_INTERVAL}
ClientAliveCountMax ${TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX}
EOF
}

ssh_selinux_port() {
  local port="$1"
  if have getenforce && [ "$(getenforce 2>/dev/null || true)" = "Enforcing" ]; then
    if ! have semanage; then
      log_info "SELinux is enforcing; installing semanage (policycoreutils-python-utils)"
      if [ "$OS_FAMILY" = "rhel" ]; then
        pm_refresh_once || true
        pm_install policycoreutils-python-utils || pm_install policycoreutils-python || true
      else
        pm_install policycoreutils-python-utils || true
      fi
    fi
    if have semanage; then
      if semanage port -l 2>/dev/null | awk '$1 == "ssh_port_t" && $2 == "tcp" { print $3 }' | tr ',' '\n' | tr -d ' ' | grep -Fxq "$port"; then
        log_debug "SELinux ssh_port_t already includes TCP port ${port}"
      else
        run_cmd "Label TCP port ${port} as ssh_port_t (SELinux)" semanage port -a -t ssh_port_t -p tcp "$port" ||
          run_cmd "Update SELinux ssh_port_t to include TCP port ${port}" semanage port -m -t ssh_port_t -p tcp "$port" ||
          log_warn "Could not label TCP port ${port} as ssh_port_t"
      fi
    else
      log_warn "semanage is unavailable; with SELinux enforcing sshd may fail to bind port ${port}"
    fi
  fi
  return 0
}

ssh_preopen_firewall_port() {
  local port="$1"
  if have ufw && ufw status 2>/dev/null | grep -q '^Status: active'; then
    run_cmd "Pre-open SSH port ${port}/tcp in active UFW firewall" ufw allow "${port}/tcp" || true
  fi
  if have firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then
    run_cmd "Pre-open SSH port ${port}/tcp in active firewalld" firewall-cmd --permanent --add-port="${port}/tcp" || true
    run_cmd "Reload firewalld" firewall-cmd --reload || true
  fi
  return 0
}

ssh_detect_service_unit() {
  if systemctl list-unit-files --no-legend ssh.service 2>/dev/null | grep -q '^ssh\.service'; then
    printf 'ssh.service'
  elif systemctl list-unit-files --no-legend sshd.service 2>/dev/null | grep -q '^sshd\.service'; then
    printf 'sshd.service'
  fi
}

ssh_apply_listen() {
  local port="$1"
  if ! is_systemd; then
    log_warn "systemd is not running (container/chroot); SSH config written but the service was not restarted"
    return 0
  fi

  # Socket-activated SSH (Ubuntu 22.10+, Debian/Ubuntu images using ssh.socket)
  if systemctl list-unit-files --no-legend ssh.socket 2>/dev/null | grep -q '^ssh\.socket'; then
    if service_enabled ssh.socket || service_active ssh.socket; then
      write_config_file "/etc/systemd/system/ssh.socket.d/listen.conf" 0644 <<EOF
# Managed by temper - socket-activated SSH listening port
[Socket]
ListenStream=
ListenStream=${port}
EOF
      run_cmd "Reload systemd manager configuration" systemctl daemon-reload || return 1
      # Restarting ssh.socket re-binds the listening socket without terminating
      # the current SSH session (ssh.service keeps existing connections alive).
      run_cmd "Restart ssh.socket to listen on port ${port}" systemctl restart ssh.socket || return 1
      return 0
    fi
  fi

  local unit=""
  unit=$(ssh_detect_service_unit)
  if [ -z "$unit" ]; then
    log_warn "No ssh/sshd systemd unit found; restart SSH manually to apply the new configuration"
    return 0
  fi
  run_cmd "Restart ${unit}" systemctl restart "$unit" || return 1
  return 0
}

ssh_harden() {
  if ! is_true "$TEMPER_SSH_HARDEN"; then
    log_info "SSH hardening disabled (TEMPER_SSH_HARDEN=0)"
    return 0
  fi
  local want_pw="${TEMPER_SSH_PASSWORD_AUTH,,}"
  local want_root="${TEMPER_PERMIT_ROOT_LOGIN,,}"
  local want_fwd="${TEMPER_SSH_ALLOW_TCP_FORWARDING,,}"
  local want_agent="${TEMPER_SSH_ALLOW_AGENT_FORWARDING,,}"
  local want_x11="${TEMPER_SSH_X11_FORWARDING,,}"
  local want_empty="${TEMPER_SSH_PERMIT_EMPTY_PASSWORDS,,}"

  if [ "$want_root" = "without-password" ]; then
    want_root="prohibit-password"
  fi
  case "$want_root" in
    no | prohibit-password | yes) ;;
    *)
      log_error "Invalid TEMPER_PERMIT_ROOT_LOGIN '${TEMPER_PERMIT_ROOT_LOGIN}' (no | prohibit-password | yes)"
      return 1
      ;;
  esac
  case "$want_pw" in
    yes | no) ;;
    *)
      log_error "Invalid TEMPER_SSH_PASSWORD_AUTH '${TEMPER_SSH_PASSWORD_AUTH}' (yes | no)"
      return 1
      ;;
  esac
  case "$want_fwd" in
    yes | no | local | remote) ;;
    *)
      log_error "Invalid TEMPER_SSH_ALLOW_TCP_FORWARDING '${TEMPER_SSH_ALLOW_TCP_FORWARDING}' (yes | local | no)"
      return 1
      ;;
  esac
  case "$want_agent" in
    yes | no) ;;
    *)
      log_error "Invalid TEMPER_SSH_ALLOW_AGENT_FORWARDING '${TEMPER_SSH_ALLOW_AGENT_FORWARDING}' (yes | no)"
      return 1
      ;;
  esac
  case "$want_x11" in
    yes | no) ;;
    *)
      log_error "Invalid TEMPER_SSH_X11_FORWARDING '${TEMPER_SSH_X11_FORWARDING}' (yes | no)"
      return 1
      ;;
  esac
  case "$want_empty" in
    yes | no) ;;
    *)
      log_error "Invalid TEMPER_SSH_PERMIT_EMPTY_PASSWORDS '${TEMPER_SSH_PERMIT_EMPTY_PASSWORDS}' (yes | no)"
      return 1
      ;;
  esac
  local v
  for v in TEMPER_SSH_MAX_AUTH_TRIES TEMPER_SSH_LOGIN_GRACE_TIME TEMPER_SSH_CLIENT_ALIVE_INTERVAL TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX; do
    if [[ ! "${!v}" =~ ^[0-9]+$ ]]; then
      log_error "Invalid numeric value for ${v}: '${!v}'"
      return 1
    fi
  done

  if ! valid_port "$SSH_PORT_EFFECTIVE"; then
    log_error "Invalid SSH port '${SSH_PORT_EFFECTIVE}'"
    return 1
  fi
  # --- Anti-lockout evaluation ---
  local eff_pw="$want_pw"
  local eff_root="$want_root"
  local root_key_ok=0 admin_key_ok=0 admin_pw_ok=0
  if [ "$SSH_ROOT_KEY_COUNT" -gt 0 ]; then root_key_ok=1; fi
  if [ "$SSH_ADMIN_KEY_COUNT" -gt 0 ]; then admin_key_ok=1; fi
  if [ "$SSH_ADMIN_HAS_PASSWORD" -eq 1 ]; then admin_pw_ok=1; fi

  if [ "$want_pw" = "no" ]; then
    if [ "$want_root" = "no" ]; then
      if [ "$admin_key_ok" -ne 1 ]; then
        log_warn "Anti-lockout: refusing PasswordAuthentication no because PermitRootLogin=no and no non-root login user has a verified SSH key"
        eff_pw="yes"
      fi
    elif [ "$root_key_ok" -ne 1 ] && [ "$admin_key_ok" -ne 1 ]; then
      log_warn "Anti-lockout: refusing PasswordAuthentication no because no verified SSH public key is installed for root or the admin user"
      eff_pw="yes"
    fi
  fi

  if [ "$want_root" = "no" ]; then
    if [ "$admin_key_ok" -eq 1 ] || { [ "$admin_pw_ok" -eq 1 ] && [ "$eff_pw" = "yes" ]; }; then
      eff_root="no"
    else
      log_warn "Anti-lockout: refusing PermitRootLogin no because no non-root admin user can log in (needs a verified SSH key or password)"
      eff_root="prohibit-password"
    fi
  fi

  log_info "SSH effective policy: port=${SSH_PORT_EFFECTIVE} PermitRootLogin=${eff_root} PasswordAuthentication=${eff_pw} AllowTcpForwarding=${want_fwd} AllowAgentForwarding=${want_agent}"
  if [ "$SSH_ROOT_KEY_COUNT" -gt 0 ] || [ "$SSH_ADMIN_KEY_COUNT" -gt 0 ]; then
    log_info "Verified SSH keys: root=${SSH_ROOT_KEY_COUNT}, admin(${ADMIN_USER_EFFECTIVE:-none})=${SSH_ADMIN_KEY_COUNT}"
  else
    log_warn "No verified SSH keys found for root or the admin user"
  fi

  if is_dry_run; then
    log_info "[dry-run] would write /etc/ssh/sshd_config.d/99-temper-hardening.conf (Port ${SSH_PORT_EFFECTIVE}, PermitRootLogin ${eff_root}, PasswordAuthentication ${eff_pw})"
    log_info "[dry-run] would validate with sshd -t, label SELinux port ${SSH_PORT_EFFECTIVE}, configure ssh.socket/service and restart SSH"
    return 0
  fi

  ssh_detect_binary
  if [ -z "$SSHD_BIN" ]; then
    log_error "OpenSSH server (sshd) is not installed; cannot apply SSH hardening"
    return 1
  fi

  # sshd requires the privilege-separation directory; systemd-tmpfiles creates
  # it on normal boots, create it defensively for minimal/container images.
  mkdir -p /run/sshd
  chmod 0755 /run/sshd
  selinux_relabel_path /run/sshd

  ssh_write_dropin "$eff_pw" "$eff_root"
  ssh_ensure_main_include

  if ! "$SSHD_BIN" -t >>"$LOG_FILE" 2>&1; then
    log_error "sshd -t validation failed - rolling back SSH configuration"
    ssh_rollback_configs
    return 1
  fi
  log_ok "sshd -t configuration test passed"

  ssh_selinux_port "$SSH_PORT_EFFECTIVE"
  ssh_preopen_firewall_port "$SSH_PORT_EFFECTIVE"

  if ! ssh_apply_listen "$SSH_PORT_EFFECTIVE"; then
    log_error "Failed to apply SSH listening configuration - rolling back"
    ssh_rollback_configs
    if is_systemd; then
      run_cmd "Reload systemd manager configuration" systemctl daemon-reload || true
      local rollback_unit=""
      rollback_unit=$(ssh_detect_service_unit)
      if [ -n "$rollback_unit" ]; then
        run_cmd "Restart ${rollback_unit} with restored configuration" systemctl restart "$rollback_unit" || true
      fi
      if service_enabled ssh.socket 2>/dev/null || service_active ssh.socket 2>/dev/null; then
        run_cmd "Restart ssh.socket with restored configuration" systemctl restart ssh.socket || true
      fi
    fi
    return 1
  fi

  local eff_port=""
  eff_port=$("$SSHD_BIN" -T 2>/dev/null | awk '$1 == "port" { print $2; exit }' || true)
  if [ -n "$eff_port" ] && [ "$eff_port" != "$SSH_PORT_EFFECTIVE" ]; then
    log_warn "Effective sshd port is ${eff_port} but ${SSH_PORT_EFFECTIVE} was requested (check Include order / ssh.socket)"
  fi
  log_ok "SSH hardened on port ${SSH_PORT_EFFECTIVE} (PermitRootLogin=${eff_root}, PasswordAuthentication=${eff_pw})"
  log_warn "Keep this session open and verify a NEW SSH login on port ${SSH_PORT_EFFECTIVE} in a second terminal before closing it"
  return 0
}

# --- TUI configuration ------------------------------------------------------
ssh_key_source_label() {
  if [ -n "${TEMPER_SSH_PUBKEY:-}" ]; then
    printf 'manual key'
  elif [ -n "${TEMPER_SSH_KEY_FILE:-}" ]; then
    printf 'key file'
  elif [ -n "${TEMPER_SSH_KEY_URL:-}" ]; then
    printf 'URL (one-time)'
  elif is_true "${TEMPER_SSH_IMPORT_ROOT_KEYS:-0}"; then
    printf 'import root keys'
  else
    printf 'none'
  fi
}

ssh_configure_admin() {
  local val="" rc=0
  while true; do
    if ! val=$(tui_inputbox "Admin user" "Non-root sudo admin username (leave empty to skip user creation)." "$TEMPER_ADMIN_USER"); then
      return 1
    fi
    if [ -z "$val" ] || { [ "$val" != "root" ] && [[ "$val" =~ ^[A-Za-z_][A-Za-z0-9_-]{0,31}$ ]]; }; then
      TEMPER_ADMIN_USER="$val"
      break
    fi
    tui_msgbox "Invalid username" "Choose a non-root username with letters, digits, underscore or hyphen (max 32 chars)."
  done
  if [ -z "$TEMPER_ADMIN_USER" ]; then
    return 0
  fi
  if ! val=$(tui_passwordbox "Admin password" "Password for '${TEMPER_ADMIN_USER}' (hidden).
Leave empty to keep TEMPER_ADMIN_PASSWORD from the environment, or to use SSH-key-only login."); then
    return 1
  fi
  if [ -n "$val" ]; then
    TEMPER_ADMIN_PASSWORD="$val"
  fi
  rc=0
  tui_ask_bool TEMPER_SUDO_NOPASSWD "Sudo rule" \
    "Allow passwordless sudo (NOPASSWD: ALL) for '${TEMPER_ADMIN_USER}'?" "$(tui_def_bool "$TEMPER_SUDO_NOPASSWD")" || rc=$?
  if [ "$rc" -eq 2 ]; then
    return 1
  fi
  return 0
}

ssh_configure_keys() {
  local val="" method=""
  while true; do
    if ! method=$(tui_menu "SSH public key" "How should the SSH public key be provided?

Keys are validated with ssh-keygen before installation. temper never embeds keys and never performs a GitHub .keys lookup." \
      "paste" "Paste SSH public key manually (recommended)" \
      "import" "Import from existing /root/.ssh/authorized_keys" \
      "url" "Fetch once from a custom URL (this run only; not stored)" \
      "skip" "Skip key setup (keeps password authentication enabled)"); then
      return 1
    fi
    case "$method" in
      paste)
        if ! val=$(tui_inputbox "SSH public key" "Paste one OpenSSH public key (ssh-ed25519 / ssh-rsa / ecdsa-sha2-...):" "$TEMPER_SSH_PUBKEY"); then
          return 1
        fi
        if [ -z "$val" ]; then
          tui_msgbox "No key entered" "No key was entered. Pick another method or skip key setup."
          continue
        fi
        TEMPER_SSH_PUBKEY="$val"
        TEMPER_SSH_KEY_FILE=""
        TEMPER_SSH_KEY_URL=""
        TEMPER_SSH_IMPORT_ROOT_KEYS=0
        return 0
        ;;
      import)
        if [ -s /root/.ssh/authorized_keys ]; then
          TEMPER_SSH_IMPORT_ROOT_KEYS=1
          TEMPER_SSH_PUBKEY=""
          TEMPER_SSH_KEY_FILE=""
          TEMPER_SSH_KEY_URL=""
          return 0
        fi
        tui_msgbox "No root keys found" "/root/.ssh/authorized_keys is missing or empty. Pick another method."
        ;;
      url)
        if ! val=$(tui_inputbox "SSH key URL" "HTTP(S) URL returning OpenSSH public key(s) - fetched once for this run:" "$TEMPER_SSH_KEY_URL"); then
          return 1
        fi
        if [[ "$val" =~ ^https?:// ]]; then
          TEMPER_SSH_KEY_URL="$val"
          TEMPER_SSH_PUBKEY=""
          TEMPER_SSH_KEY_FILE=""
          TEMPER_SSH_IMPORT_ROOT_KEYS=0
          return 0
        fi
        tui_msgbox "Invalid URL" "Enter an http:// or https:// URL."
        ;;
      skip)
        TEMPER_SSH_PUBKEY=""
        TEMPER_SSH_KEY_FILE=""
        TEMPER_SSH_KEY_URL=""
        TEMPER_SSH_IMPORT_ROOT_KEYS=0
        TEMPER_SSH_PASSWORD_AUTH="yes"
        return 0
        ;;
    esac
  done
}

ssh_configure_port() {
  local val=""
  while true; do
    if ! val=$(tui_inputbox "SSH port" "SSH listening port (1-65535). Remember to allow it in the firewall if you change it." "$TEMPER_SSH_PORT"); then
      return 1
    fi
    if valid_port "$val"; then
      TEMPER_SSH_PORT="$val"
      return 0
    fi
    tui_msgbox "Invalid port" "Enter a number between 1 and 65535."
  done
}

ssh_configure_auth() {
  local val=""
  if ! val=$(tui_menu "Root SSH login" "PermitRootLogin policy:

- prohibit-password: root may log in with an SSH key only (recommended)
- no: root may not log in over SSH at all (needs another login user)
- yes: root may log in with password or key (least secure)" \
    "prohibit-password" "prohibit-password: root key login only (recommended)" \
    "no" "no: disable root SSH login entirely" \
    "yes" "yes: allow root password and key login"); then
    return 1
  fi
  TEMPER_PERMIT_ROOT_LOGIN="$val"

  if ! val=$(tui_menu "SSH password authentication" "PasswordAuthentication:

'no' is only applied when a valid SSH key is installed for an accessible
login user (anti-lockout rule); otherwise it is forced back to 'yes'." \
    "yes" "yes: allow SSH password login (safe default)" \
    "no" "no: SSH keys only (requires a verified key)"); then
    return 1
  fi
  TEMPER_SSH_PASSWORD_AUTH="$val"
  return 0
}

ssh_configure_forwarding() {
  local val="" adef="no" rc=0
  if ! val=$(tui_menu "SSH TCP forwarding" "AllowTcpForwarding trade-off:

- yes   - allow local (-L), remote (-R) and dynamic (-D) SSH tunnels
- local - allow only local/dynamic tunnels (-L/-D), not remote (-R)
- no    - disable all TCP forwarding (hardest, but breaks SSH tunnels/VPNs)" \
    "yes" "yes: allow local, remote and dynamic tunnels (recommended)" \
    "local" "local: allow only local/dynamic tunnels (-L / -D)" \
    "no" "no: disable all SSH TCP forwarding"); then
    return 1
  fi
  TEMPER_SSH_ALLOW_TCP_FORWARDING="$val"
  if [ "${TEMPER_SSH_ALLOW_AGENT_FORWARDING,,}" = "yes" ]; then
    adef="yes"
  fi
  tui_yesno "SSH agent forwarding" "AllowAgentForwarding?

Agent forwarding lets you use your local SSH agent on this server (convenient,
but a compromised server can use your agent). 'no' is recommended." "$adef" || rc=$?
  if [ "$rc" -eq 2 ]; then
    return 1
  fi
  if [ "$rc" -eq 0 ]; then
    TEMPER_SSH_ALLOW_AGENT_FORWARDING="yes"
  else
    TEMPER_SSH_ALLOW_AGENT_FORWARDING="no"
  fi
  return 0
}

module_ssh_configure() {
  local choice=""
  while true; do
    if ! choice=$(tui_hub "SSH & user settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." \
      "admin" "Admin user ........... [${TEMPER_ADMIN_USER:-none} | NOPASSWD: $(tui_state "$TEMPER_SUDO_NOPASSWD")]" \
      "keys" "SSH public key ....... [$(ssh_key_source_label)]" \
      "port" "SSH port ............. [${TEMPER_SSH_PORT}]" \
      "auth" "Root & password auth . [root: ${TEMPER_PERMIT_ROOT_LOGIN} | pw: ${TEMPER_SSH_PASSWORD_AUTH}]" \
      "forward" "Forwarding ........... [TCP: ${TEMPER_SSH_ALLOW_TCP_FORWARDING} | Agent: ${TEMPER_SSH_ALLOW_AGENT_FORWARDING}]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      admin) ssh_configure_admin || return 1 ;;
      keys) ssh_configure_keys || return 1 ;;
      port) ssh_configure_port || return 1 ;;
      auth) ssh_configure_auth || return 1 ;;
      forward) ssh_configure_forwarding || return 1 ;;
    esac
  done
}

module_ssh_summary() {
  local key_source="none"
  if [ -n "${TEMPER_SSH_PUBKEY:-}" ]; then
    key_source="manual public key (TEMPER_SSH_PUBKEY)"
  elif [ -n "${TEMPER_SSH_KEY_FILE:-}" ]; then
    key_source="key file (${TEMPER_SSH_KEY_FILE})"
  elif [ -n "${TEMPER_SSH_KEY_URL:-}" ]; then
    key_source="one-time fetch from URL"
  elif is_true "${TEMPER_SSH_IMPORT_ROOT_KEYS:-0}"; then
    key_source="import from /root/.ssh/authorized_keys"
  fi
  if [ -n "$TEMPER_ADMIN_USER" ]; then
    printf '  Admin user: %s (sudo %s, password set: %s)\n' "$TEMPER_ADMIN_USER" \
      "$(if is_true "$TEMPER_SUDO_NOPASSWD"; then printf 'NOPASSWD'; else printf 'password required'; fi)" \
      "$(if [ -n "${TEMPER_ADMIN_PASSWORD:-}" ]; then printf 'yes'; else printf 'no/key-only'; fi)"
  else
    printf '  Admin user: <none - skip user creation>\n'
  fi
  printf '  SSH key source: %s (target user: %s)\n' "$key_source" "${TEMPER_SSH_KEY_TARGET_USER:-${TEMPER_ADMIN_USER:-root}}"
  printf '  SSH hardening: %s | port=%s PermitRootLogin=%s PasswordAuthentication=%s\n' \
    "$(tui_state "$TEMPER_SSH_HARDEN")" "$TEMPER_SSH_PORT" "$TEMPER_PERMIT_ROOT_LOGIN" "$TEMPER_SSH_PASSWORD_AUTH"
  printf '  AllowTcpForwarding=%s AllowAgentForwarding=%s X11Forwarding=%s MaxAuthTries=%s\n' \
    "$TEMPER_SSH_ALLOW_TCP_FORWARDING" "$TEMPER_SSH_ALLOW_AGENT_FORWARDING" "$TEMPER_SSH_X11_FORWARDING" "$TEMPER_SSH_MAX_AUTH_TRIES"
  printf '  LoginGraceTime=%s ClientAliveInterval=%s ClientAliveCountMax=%s\n' \
    "$TEMPER_SSH_LOGIN_GRACE_TIME" "$TEMPER_SSH_CLIENT_ALIVE_INTERVAL" "$TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX"
}

# --- Module entry point -----------------------------------------------------
module_ssh_run() {
  local rc=0
  SSHD_BIN=""
  INSTALLED_KEY_TARGET=""
  INSTALLED_KEY_COUNT=0
  SSH_PORT_EFFECTIVE="${TEMPER_SSH_PORT:-22}"
  if ! valid_port "$SSH_PORT_EFFECTIVE"; then
    log_error "Invalid TEMPER_SSH_PORT '${SSH_PORT_EFFECTIVE}'"
    return 1
  fi

  if ! is_dry_run; then
    ensure_openssh_installed || rc=1
  else
    ssh_detect_binary
  fi

  ensure_admin_user || rc=1
  ssh_install_keys || rc=1
  ssh_evaluate_access_state
  if is_true "$TEMPER_SSH_HARDEN"; then
    ssh_harden || rc=1
  fi
  return "$rc"
}
