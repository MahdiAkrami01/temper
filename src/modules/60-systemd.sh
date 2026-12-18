# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 60-systemd.sh - journald, system.conf.d, user.conf.d, security limits
# ---------------------------------------------------------------------------

systemd_validate_value() {
  local name="$1" value="$2"
  if [[ ! "$value" =~ ^[A-Za-z0-9.:_+-]+$ ]]; then
    log_error "Invalid value for ${name}: '${value}'"
    return 1
  fi
  return 0
}

systemd_validate_settings() {
  local ok=0
  case "${TEMPER_JOURNALD_STORAGE,,}" in
    persistent | volatile | auto) ;;
    *)
      log_error "Invalid TEMPER_JOURNALD_STORAGE '${TEMPER_JOURNALD_STORAGE}' (persistent | volatile | auto)"
      ok=1
      ;;
  esac
  case "${TEMPER_JOURNALD_COMPRESS,,}" in
    yes | no) ;;
    *)
      log_error "Invalid TEMPER_JOURNALD_COMPRESS '${TEMPER_JOURNALD_COMPRESS}' (yes | no)"
      ok=1
      ;;
  esac
  systemd_validate_value TEMPER_JOURNALD_SYSTEM_MAX_USE "$TEMPER_JOURNALD_SYSTEM_MAX_USE" || ok=1
  systemd_validate_value TEMPER_JOURNALD_RUNTIME_MAX_USE "$TEMPER_JOURNALD_RUNTIME_MAX_USE" || ok=1
  systemd_validate_value TEMPER_JOURNALD_MAX_RETENTION "$TEMPER_JOURNALD_MAX_RETENTION" || ok=1
  systemd_validate_value TEMPER_JOURNALD_RATE_LIMIT_INTERVAL "$TEMPER_JOURNALD_RATE_LIMIT_INTERVAL" || ok=1
  systemd_validate_value TEMPER_JOURNALD_RATE_LIMIT_BURST "$TEMPER_JOURNALD_RATE_LIMIT_BURST" || ok=1
  systemd_validate_value TEMPER_STOP_TIMEOUT "$TEMPER_STOP_TIMEOUT" || ok=1
  local v
  for v in TEMPER_SYSTEM_NOFILE TEMPER_USER_NOFILE TEMPER_LIMITS_NOFILE; do
    if [[ ! "${!v}" =~ ^[0-9]+$ ]]; then
      log_error "Invalid numeric value for ${v}: '${!v}'"
      ok=1
    fi
  done
  return "$ok"
}

systemd_write_all() {
  local any_changed=0

  # --- journald ---
  write_config_file "/etc/systemd/journald.conf.d/99-temper.conf" 0644 <<EOF
# Managed by temper - journald configuration
[Journal]
Storage=${TEMPER_JOURNALD_STORAGE}
SystemMaxUse=${TEMPER_JOURNALD_SYSTEM_MAX_USE}
RuntimeMaxUse=${TEMPER_JOURNALD_RUNTIME_MAX_USE}
MaxRetentionSec=${TEMPER_JOURNALD_MAX_RETENTION}
Compress=${TEMPER_JOURNALD_COMPRESS}
RateLimitIntervalSec=${TEMPER_JOURNALD_RATE_LIMIT_INTERVAL}
RateLimitBurst=${TEMPER_JOURNALD_RATE_LIMIT_BURST}
EOF
  if [ "$WRITE_CHANGED" -eq 1 ]; then
    any_changed=1
    if is_systemd && ! is_dry_run; then
      run_cmd "Restart systemd-journald to apply drop-in" systemctl restart systemd-journald || true
    fi
  else
    log_debug "journald drop-in unchanged; not restarting systemd-journald"
  fi

  # --- system manager ---
  write_config_file "/etc/systemd/system.conf.d/99-temper.conf" 0644 <<EOF
# Managed by temper - systemd manager configuration
[Manager]
DefaultTimeoutStopSec=${TEMPER_STOP_TIMEOUT}
DefaultLimitNOFILE=${TEMPER_SYSTEM_NOFILE}
EOF
  if [ "$WRITE_CHANGED" -eq 1 ]; then
    any_changed=1
  fi

  # --- user manager ---
  write_config_file "/etc/systemd/user.conf.d/99-temper.conf" 0644 <<EOF
# Managed by temper - systemd user manager configuration
[Manager]
DefaultTimeoutStopSec=${TEMPER_STOP_TIMEOUT}
DefaultLimitNOFILE=${TEMPER_USER_NOFILE}
EOF
  if [ "$WRITE_CHANGED" -eq 1 ]; then
    any_changed=1
  fi

  # --- PAM / security limits ---
  write_config_file "/etc/security/limits.d/99-temper.conf" 0644 <<EOF
# Managed by temper - security limits
* soft nofile ${TEMPER_LIMITS_NOFILE}
* hard nofile ${TEMPER_LIMITS_NOFILE}
root soft nofile ${TEMPER_LIMITS_NOFILE}
root hard nofile ${TEMPER_LIMITS_NOFILE}
EOF
  if [ "$WRITE_CHANGED" -eq 1 ]; then
    any_changed=1
  fi

  if [ "$any_changed" -eq 1 ] && is_systemd && ! is_dry_run; then
    run_cmd "Reload systemd manager configuration" systemctl daemon-reload || true
  fi
  if [ "$any_changed" -eq 1 ]; then
    log_info "system.conf.d / user.conf.d manager limits take full effect after daemon-reexec or reboot"
  fi
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_systemd_configure() {
  local choice="" val=""
  while true; do
    if ! choice=$(tui_hub "Systemd & logging settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." \
      "storage" "journald storage ...... [${TEMPER_JOURNALD_STORAGE}]" \
      "size" "journald size ......... [SystemMaxUse ${TEMPER_JOURNALD_SYSTEM_MAX_USE} | Runtime ${TEMPER_JOURNALD_RUNTIME_MAX_USE}]" \
      "retention" "journald retention .... [${TEMPER_JOURNALD_MAX_RETENTION}]" \
      "timeout" "Manager stop timeout .. [${TEMPER_STOP_TIMEOUT}]" \
      "nofile" "Open file limit ....... [${TEMPER_LIMITS_NOFILE}]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      storage)
        if ! val=$(tui_menu "journald storage" "Where should the journal be stored?" \
          "persistent" "persistent: store logs on disk (recommended)" \
          "volatile" "volatile: keep logs in RAM only" \
          "auto" "auto: systemd default behaviour"); then
          return 1
        fi
        TEMPER_JOURNALD_STORAGE="$val"
        ;;
      size)
        if ! val=$(tui_inputbox "journald limits" "Maximum disk space for the journal (SystemMaxUse), e.g. 500M, 2G:" "$TEMPER_JOURNALD_SYSTEM_MAX_USE"); then
          return 1
        fi
        TEMPER_JOURNALD_SYSTEM_MAX_USE="$val"
        if ! val=$(tui_inputbox "journald limits" "Maximum RAM for the runtime journal (RuntimeMaxUse), e.g. 64M:" "$TEMPER_JOURNALD_RUNTIME_MAX_USE"); then
          return 1
        fi
        TEMPER_JOURNALD_RUNTIME_MAX_USE="$val"
        ;;
      retention)
        if ! val=$(tui_inputbox "journald retention" "Maximum log retention (MaxRetentionSec), e.g. 1month, 2week, 90d:" "$TEMPER_JOURNALD_MAX_RETENTION"); then
          return 1
        fi
        TEMPER_JOURNALD_MAX_RETENTION="$val"
        ;;
      timeout)
        if ! val=$(tui_inputbox "systemd stop timeout" "DefaultTimeoutStopSec for system and user managers (e.g. 15s):" "$TEMPER_STOP_TIMEOUT"); then
          return 1
        fi
        TEMPER_STOP_TIMEOUT="$val"
        ;;
      nofile)
        if ! val=$(tui_inputbox "Open file limit" "DefaultLimitNOFILE / security limits nofile:" "$TEMPER_LIMITS_NOFILE"); then
          return 1
        fi
        TEMPER_LIMITS_NOFILE="$val"
        TEMPER_SYSTEM_NOFILE="$val"
        TEMPER_USER_NOFILE="$val"
        ;;
    esac
  done
}

module_systemd_summary() {
  printf '  journald: storage=%s SystemMaxUse=%s RuntimeMaxUse=%s MaxRetentionSec=%s Compress=%s\n' \
    "$TEMPER_JOURNALD_STORAGE" "$TEMPER_JOURNALD_SYSTEM_MAX_USE" "$TEMPER_JOURNALD_RUNTIME_MAX_USE" \
    "$TEMPER_JOURNALD_MAX_RETENTION" "$TEMPER_JOURNALD_COMPRESS"
  printf '  journald rate limit: %s / burst %s\n' "$TEMPER_JOURNALD_RATE_LIMIT_INTERVAL" "$TEMPER_JOURNALD_RATE_LIMIT_BURST"
  printf '  manager: DefaultTimeoutStopSec=%s, DefaultLimitNOFILE=%s (user %s)\n' \
    "$TEMPER_STOP_TIMEOUT" "$TEMPER_SYSTEM_NOFILE" "$TEMPER_USER_NOFILE"
  printf '  security limits: nofile=%s\n' "$TEMPER_LIMITS_NOFILE"
}

# --- Module entry point -----------------------------------------------------
module_systemd_run() {
  if ! is_true "$TEMPER_SYSTEMD"; then
    log_info "systemd settings disabled (TEMPER_SYSTEMD=0)"
    return 0
  fi
  systemd_validate_settings || return 1
  systemd_write_all || return 1
  log_ok "Systemd and logging settings applied"
  return 0
}
