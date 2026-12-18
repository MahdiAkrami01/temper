# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 50-tuned.sh - tuned + custom profile (virtual-guest / throughput-performance)
#               with TCP BBR + FQ and tuned sysctl (no conflicting sysctl.d)
# ---------------------------------------------------------------------------

# tuned 2.23 moved stock profiles to /usr/lib/tuned/profiles and custom ones to
# /etc/tuned/profiles. Older releases use /usr/lib/tuned/<name> and /etc/tuned/<name>.
tuned_profile_available() {
  local name="$1"
  local p
  for p in \
    "/usr/lib/tuned/profiles/${name}/tuned.conf" \
    "/etc/tuned/profiles/${name}/tuned.conf" \
    "/usr/lib/tuned/${name}/tuned.conf" \
    "/etc/tuned/${name}/tuned.conf" \
    "/usr/share/tuned/profiles/${name}/tuned.conf"; do
    if [ -f "$p" ]; then
      return 0
    fi
  done
  if have tuned-adm && tuned-adm list 2>/dev/null | grep -Eq "(^|[[:space:]])${name}([[:space:]]|$)"; then
    return 0
  fi
  return 1
}

# Compare dotted versions: version_ge 2.24.0 2.23
version_ge() {
  local have_v="$1"
  local need="$2"
  awk -v a="$have_v" -v b="$need" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, ".");
    for (i = 1; i <= (n > m ? n : m); i++) {
      xv = (i <= n) ? x[i] + 0 : 0
      yv = (i <= m) ? y[i] + 0 : 0
      if (xv > yv) exit 0
      if (xv < yv) exit 1
    }
    exit 0
  }'
}

tuned_version() {
  local out="" ver=""
  if have tuned-adm; then
    out=$(tuned-adm --version 2>/dev/null || true)
    ver=$(printf '%s' "$out" | grep -oE '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -n 1 || true)
  fi
  if [ -z "$ver" ] && have tuned; then
    out=$(tuned --version 2>/dev/null || true)
    ver=$(printf '%s' "$out" | grep -oE '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -n 1 || true)
  fi
  printf '%s' "$ver"
}

# Directory where a custom tuned profile must live on this system.
tuned_profile_base_dir() {
  if [ -d /etc/tuned/profiles ] || [ -d /usr/lib/tuned/profiles ]; then
    printf '/etc/tuned/profiles'
    return 0
  fi
  local ver=""
  ver=$(tuned_version)
  if [ -n "$ver" ] && version_ge "$ver" 2.23; then
    printf '/etc/tuned/profiles'
    return 0
  fi
  printf '/etc/tuned'
}

# Remove a stale profile left in the old location by an earlier temper run.
tuned_cleanup_stale_profile() {
  local base="$1"
  local stale="/etc/tuned/${TEMPER_TUNED_PROFILE}/tuned.conf"
  [ "$base" = "/etc/tuned/profiles" ] || return 0
  [ -f "$stale" ] || return 0
  if head -n 1 "$stale" 2>/dev/null | grep -q 'Managed by temper'; then
    log_debug "Removing stale tuned profile from the old path: ${stale}"
    remove_file "$stale"
    rmdir "$(dirname "$stale")" 2>/dev/null || true
  else
    log_debug "Old tuned profile exists at ${stale} but was not written by temper; leaving it alone"
  fi
  return 0
}

tuned_resolve_base_profile() {
  local base="${TEMPER_TUNED_BASE_PROFILE:-auto}"
  if [ -z "$base" ] || [ "$base" = "auto" ]; then
    if [ "$IS_VM" -eq 1 ] || [ "$IS_KVM" -eq 1 ]; then
      base="virtual-guest"
    else
      base="throughput-performance"
    fi
  fi
  if is_dry_run && ! have tuned-adm; then
    printf '%s' "$base"
    return 0
  fi
  if tuned_profile_available "$base"; then
    printf '%s' "$base"
    return 0
  fi
  local fb
  for fb in virtual-guest throughput-performance balanced; do
    if tuned_profile_available "$fb"; then
      log_warn "tuned base profile '${base}' not found; using '${fb}'" >&2
      printf '%s' "$fb"
      return 0
    fi
  done
  log_warn "No standard tuned base profile found; keeping '${base}'" >&2
  printf '%s' "$base"
  return 0
}

tuned_bbr_available() {
  if [ -r /proc/sys/net/ipv4/tcp_available_congestion_control ] &&
    grep -qw bbr /proc/sys/net/ipv4/tcp_available_congestion_control; then
    return 0
  fi
  if [ -d /sys/module/tcp_bbr ]; then
    return 0
  fi
  if ! have modprobe; then
    return 1
  fi
  if is_dry_run; then
    modprobe -n tcp_bbr >/dev/null 2>&1 && return 0
    return 1
  fi
  modprobe tcp_bbr >/dev/null 2>&1 || true
  if [ -d /sys/module/tcp_bbr ]; then
    return 0
  fi
  if [ -r /proc/sys/net/ipv4/tcp_available_congestion_control ] &&
    grep -qw bbr /proc/sys/net/ipv4/tcp_available_congestion_control; then
    return 0
  fi
  return 1
}

tuned_validate_settings() {
  local ok=0
  if [[ ! "${TEMPER_TUNED_PROFILE:-}" =~ ^[A-Za-z0-9_.-]+$ ]]; then
    log_error "Invalid TEMPER_TUNED_PROFILE '${TEMPER_TUNED_PROFILE}'"
    ok=1
  fi
  if [[ -n "${TEMPER_TUNED_BASE_PROFILE:-}" && ! "${TEMPER_TUNED_BASE_PROFILE}" =~ ^[A-Za-z0-9_.-]+$ ]]; then
    log_error "Invalid TEMPER_TUNED_BASE_PROFILE '${TEMPER_TUNED_BASE_PROFILE}'"
    ok=1
  fi
  local v
  for v in TEMPER_SOMAXCONN TEMPER_NETDEV_MAX_BACKLOG TEMPER_TCP_MAX_SYN_BACKLOG \
    TEMPER_TCP_FASTOPEN TEMPER_TCP_TW_REUSE TEMPER_RP_FILTER TEMPER_INOTIFY_WATCHES \
    TEMPER_INOTIFY_INSTANCES TEMPER_FILE_MAX TEMPER_SWAPPINESS_ZRAM TEMPER_SWAPPINESS_DISK \
    TEMPER_VFS_CACHE_PRESSURE TEMPER_DIRTY_BACKGROUND_RATIO TEMPER_DIRTY_RATIO; do
    if [[ ! "${!v}" =~ ^[0-9]+$ ]]; then
      log_error "Invalid numeric value for ${v}: '${!v}'"
      ok=1
    fi
  done
  return "$ok"
}

# tuned_write_profile <base-profile> <bbr:0|1> <swappiness> <zram:0|1>
tuned_write_profile() {
  local base="$1"
  local bbr="$2"
  local swappiness="$3"
  local zram="$4"
  local base_dir
  base_dir=$(tuned_profile_base_dir)
  tuned_cleanup_stale_profile "$base_dir"
  local profile_dir="${base_dir}/${TEMPER_TUNED_PROFILE}"
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/tuned.XXXXXX")

  {
    printf '# Managed by temper - custom tuned profile\n'
    printf '# BBR/FQ and sysctls live here so tuned owns them (no conflicting sysctl.d).\n'
    printf '[main]\n'
    printf 'summary=temper production profile (network throughput, containers, inotify)\n'
    printf 'include=%s\n' "$base"
    printf '\n[sysctl]\n'
    if [ "$bbr" -eq 1 ]; then
      printf 'net.core.default_qdisc = fq\n'
      printf 'net.ipv4.tcp_congestion_control = bbr\n'
    fi
    printf 'net.core.somaxconn = %s\n' "$TEMPER_SOMAXCONN"
    printf 'net.core.netdev_max_backlog = %s\n' "$TEMPER_NETDEV_MAX_BACKLOG"
    printf 'net.ipv4.tcp_max_syn_backlog = %s\n' "$TEMPER_TCP_MAX_SYN_BACKLOG"
    printf 'net.ipv4.tcp_fastopen = %s\n' "$TEMPER_TCP_FASTOPEN"
    printf 'net.ipv4.tcp_tw_reuse = %s\n' "$TEMPER_TCP_TW_REUSE"
    printf 'net.ipv4.conf.all.rp_filter = %s\n' "$TEMPER_RP_FILTER"
    printf 'net.ipv4.conf.default.rp_filter = %s\n' "$TEMPER_RP_FILTER"
    printf 'fs.inotify.max_user_watches = %s\n' "$TEMPER_INOTIFY_WATCHES"
    printf 'fs.inotify.max_user_instances = %s\n' "$TEMPER_INOTIFY_INSTANCES"
    printf 'fs.file-max = %s\n' "$TEMPER_FILE_MAX"
    printf 'vm.swappiness = %s\n' "$swappiness"
    printf 'vm.vfs_cache_pressure = %s\n' "$TEMPER_VFS_CACHE_PRESSURE"
    if [ "$zram" -eq 1 ]; then
      printf 'vm.page-cluster = 0\n'
      printf 'vm.watermark_boost_factor = 0\n'
      printf 'vm.watermark_scale_factor = 125\n'
    fi
    printf 'vm.dirty_background_ratio = %s\n' "$TEMPER_DIRTY_BACKGROUND_RATIO"
    printf 'vm.dirty_ratio = %s\n' "$TEMPER_DIRTY_RATIO"
  } >"$tmp"

  write_config_file "${profile_dir}/tuned.conf" 0644 <"$tmp"
  rm -f "$tmp"
}

tuned_apply_profile() {
  local profile="$1"
  if ! is_systemd; then
    log_warn "systemd is not running (container/chroot); tuned profile written but not activated"
    return 0
  fi
  run_cmd "Enable and start tuned" systemctl enable --now tuned || return 1
  local attempt=1 ok=0
  while [ "$attempt" -le 6 ]; do
    if tuned-adm profile "$profile" >>"$LOG_FILE" 2>&1; then
      ok=1
      break
    fi
    sleep 1
    attempt=$((attempt + 1))
  done
  if [ "$ok" -ne 1 ]; then
    log_error "tuned-adm profile ${profile} failed after retries (see ${LOG_FILE})"
    return 1
  fi
  local active=""
  active=$(tuned-adm active 2>/dev/null | sed -n 's/^Current active profile:[[:space:]]*//p' | head -n 1 || true)
  if [ -n "$active" ]; then
    log_ok "Activated tuned profile: ${active}"
  else
    log_ok "Activated tuned profile: ${profile}"
  fi
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_tuned_configure() {
  local choice="" val="" detected="virtual-guest"
  if [ "$IS_VM" -ne 1 ] && [ "$IS_KVM" -ne 1 ]; then
    detected="throughput-performance"
  fi
  while true; do
    if ! choice=$(tui_hub "Performance settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - detected system type: $(virt_label)." \
      "base" "tuned base profile .... [${TEMPER_TUNED_BASE_PROFILE} -> ${detected}]" \
      "bbr" "TCP BBR + FQ .......... [$(tui_state "$TEMPER_BBR")]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      base)
        if ! val=$(tui_menu "tuned base profile" "Which parent tuned profile should the custom '${TEMPER_TUNED_PROFILE}' profile include?" \
          "auto" "auto: pick from detected system type (recommended)" \
          "virtual-guest" "virtual-guest: optimized for virtual machines" \
          "throughput-performance" "throughput-performance: optimized for bare metal" \
          "balanced" "balanced: general purpose"); then
          return 1
        fi
        TEMPER_TUNED_BASE_PROFILE="$val"
        ;;
      bbr)
        if ! tui_ask_bool TEMPER_BBR "TCP BBR + FQ" \
          "Enable TCP BBR congestion control with the FQ qdisc?

Requires the tcp_bbr kernel module (verified automatically before enabling)." \
          "$(tui_def_bool "$TEMPER_BBR")"; then
          return 1
        fi
        ;;
    esac
  done
}

module_tuned_summary() {
  printf '  tuned profile: %s (base: %s -> detected: %s)\n' \
    "$TEMPER_TUNED_PROFILE" "$TEMPER_TUNED_BASE_PROFILE" "$(virt_label)"
  printf '  TCP BBR + FQ: %s | somaxconn=%s netdev_max_backlog=%s tcp_max_syn_backlog=%s\n' \
    "$(tui_state "$TEMPER_BBR")" "$TEMPER_SOMAXCONN" "$TEMPER_NETDEV_MAX_BACKLOG" "$TEMPER_TCP_MAX_SYN_BACKLOG"
  printf '  inotify watches=%s instances=%s file-max=%s rp_filter=%s\n' \
    "$TEMPER_INOTIFY_WATCHES" "$TEMPER_INOTIFY_INSTANCES" "$TEMPER_FILE_MAX" "$TEMPER_RP_FILTER"
  printf '  swappiness: zram-only=%s, with disk swap=%s\n' "$TEMPER_SWAPPINESS_ZRAM" "$TEMPER_SWAPPINESS_DISK"
}

# --- Module entry point -----------------------------------------------------
module_tuned_run() {
  if ! is_true "$TEMPER_TUNED"; then
    log_info "tuned configuration disabled (TEMPER_TUNED=0)"
    return 0
  fi
  tuned_validate_settings || return 1

  if ! pkg_is_installed tuned; then
    if ! pm_refresh_once; then
      log_error "Could not refresh package metadata to install tuned"
      return 1
    fi
    if ! pm_install tuned; then
      log_error "Could not install tuned"
      return 1
    fi
  fi

  local base=""
  base=$(tuned_resolve_base_profile)
  local bbr_ok=0
  if is_true "$TEMPER_BBR"; then
    if tuned_bbr_available; then
      bbr_ok=1
      write_config_file "/etc/modules-load.d/temper-bbr.conf" 0644 <<'EOF'
# Managed by temper - load TCP BBR congestion control at boot
tcp_bbr
EOF
    else
      log_warn "tcp_bbr module is not available on this kernel; BBR/FQ omitted from the tuned profile"
    fi
  fi

  local zram_flag=0
  if is_zram_active || zram_device_exists; then
    zram_flag=1
  elif is_dry_run && [ "${SELECTED[memory]:-0}" = "1" ] && is_true "$TEMPER_ZRAM"; then
    zram_flag=1
  fi
  local swappiness="$TEMPER_SWAPPINESS_DISK"
  if [ "$zram_flag" -eq 1 ]; then
    if has_disk_swap || is_true "$TEMPER_SWAPFILE"; then
      swappiness="$TEMPER_SWAPPINESS_DISK"
      log_info "ZRAM + disk swap detected: using vm.swappiness=${swappiness}"
    else
      swappiness="$TEMPER_SWAPPINESS_ZRAM"
      log_info "ZRAM-only swap detected: using vm.swappiness=${swappiness}"
    fi
  else
    log_info "No ZRAM detected: using vm.swappiness=${swappiness}"
  fi

  tuned_write_profile "$base" "$bbr_ok" "$swappiness" "$zram_flag"
  log_ok "Wrote $(tuned_profile_base_dir)/${TEMPER_TUNED_PROFILE}/tuned.conf (base=${base}, bbr=${bbr_ok}, zram=${zram_flag}, swappiness=${swappiness})"

  # tuned caches the profile list; restart it when the profile just changed so
  # the first `tuned-adm profile` attempt succeeds on new tuned versions.
  if [ "$WRITE_CHANGED" -eq 1 ] && is_systemd && service_active tuned; then
    run_cmd "Restart tuned to pick up the updated profile" systemctl restart tuned || true
  fi

  if is_dry_run; then
    log_info "[dry-run] would enable tuned and activate profile '${TEMPER_TUNED_PROFILE}'"
    return 0
  fi
  tuned_apply_profile "$TEMPER_TUNED_PROFILE" || return 1
  return 0
}
