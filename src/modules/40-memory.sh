# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 40-memory.sh - zram-generator (zstd) + optional emergency swapfile
# ---------------------------------------------------------------------------

zram_generator_present() {
  [ -x /usr/lib/systemd/system-generators/zram-generator ] && return 0
  [ -x /usr/libexec/systemd/system-generators/zram-generator ] && return 0
  have zram-generator && return 0
  return 1
}

zram_size_valid() {
  local s="${1:-}"
  [[ "$s" =~ ^[0-9]+$ ]] && return 0
  [[ "$s" =~ ^ram([[:space:]]*/[[:space:]]*[0-9]+)?$ ]] && return 0
  [[ "$s" =~ ^min\([[:space:]]*ram([[:space:]]*/[[:space:]]*[0-9]+)?[[:space:]]*,[[:space:]]*[0-9]+[[:space:]]*\)$ ]] && return 0
  return 1
}

# Compute the effective ZRAM size in MiB (used by the native-unit fallback).
zram_size_mb() {
  local spec="${TEMPER_ZRAM_SIZE:-min(ram / 2, 4096)}"
  local ram="$1"
  local compact="${spec// /}"
  local n="" cap="" div=""

  if [[ "$compact" =~ ^[0-9]+$ ]]; then
    printf '%s' "$compact"
    return 0
  fi
  if [[ "$compact" =~ ^min\(ram/([0-9]+),([0-9]+)\)$ ]]; then
    div="${BASH_REMATCH[1]}"
    cap="${BASH_REMATCH[2]}"
    n=$((ram / div))
    if [ "$n" -gt "$cap" ]; then
      n="$cap"
    fi
  elif [[ "$compact" =~ ^ram/([0-9]+)$ ]]; then
    div="${BASH_REMATCH[1]}"
    n=$((ram / div))
  elif [ "$compact" = "ram" ]; then
    n="$ram"
  else
    n=$((ram / 2))
    if [ "$n" -gt 4096 ]; then
      n=4096
    fi
  fi
  if [ "$n" -lt 16 ]; then
    n=16
  fi
  printf '%s' "$n"
}

zram_validate_settings() {
  local ok=0
  if ! zram_size_valid "$TEMPER_ZRAM_SIZE"; then
    log_error "Invalid TEMPER_ZRAM_SIZE '${TEMPER_ZRAM_SIZE}' (use MiB, 'ram', 'ram / N' or 'min(ram / N, M)')"
    ok=1
  fi
  case "${TEMPER_ZRAM_ALGO,,}" in
    zstd | lz4 | lzo | lzo-rle | lz4hc | deflate | 842) ;;
    *)
      log_error "Unsupported TEMPER_ZRAM_ALGO '${TEMPER_ZRAM_ALGO}' (suggested: zstd, lz4, lzo-rle)"
      ok=1
      ;;
  esac
  if ! valid_port "$TEMPER_ZRAM_PRIORITY"; then
    log_error "Invalid TEMPER_ZRAM_PRIORITY '${TEMPER_ZRAM_PRIORITY}'"
    ok=1
  fi
  return "$ok"
}

ZRAM_ALGO_EFFECTIVE=""

# Pick a compression algorithm the running kernel really supports. Some cloud
# kernels (for example Debian cloud-amd64) build zram without zstd.
zram_resolve_algorithm() {
  local wanted_algo="${TEMPER_ZRAM_ALGO,,}"
  local supported_algos="" candidate=""
  ZRAM_ALGO_EFFECTIVE="$wanted_algo"
  if ! is_dry_run; then
    modprobe zram >/dev/null 2>&1 || true
  fi
  if [ -r /sys/block/zram0/comp_algorithm ]; then
    supported_algos=$(tr ' ' '\n' </sys/block/zram0/comp_algorithm | tr -d '[]' | grep -v '^$' | tr '\n' ' ')
    if ! printf '%s' " ${supported_algos} " | grep -qw -- "$wanted_algo"; then
      for candidate in lz4 lzo-rle lzo; do
        if printf '%s' " ${supported_algos} " | grep -qw -- "$candidate"; then
          log_warn "Kernel zram does not support '${wanted_algo}' compression (available: ${supported_algos% }); falling back to '${candidate}'"
          ZRAM_ALGO_EFFECTIVE="$candidate"
          return 0
        fi
      done
      log_warn "Kernel zram supports none of ${wanted_algo}/lz4/lzo-rle/lzo (available: ${supported_algos% }); keeping '${wanted_algo}'"
    fi
  fi
  return 0
}

zram_write_generator_config() {
  write_config_file "/etc/systemd/zram-generator.conf" 0644 <<EOF
# Managed by temper - zram-generator configuration
[zram0]
zram-size = ${TEMPER_ZRAM_SIZE}
compression-algorithm = ${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO}
swap-priority = ${TEMPER_ZRAM_PRIORITY}
EOF
}

zram_install_generator() {
  if zram_generator_present; then
    return 0
  fi
  local pkg="systemd-zram-generator"
  if [ "$OS_FAMILY" = "rhel" ]; then
    pkg="zram-generator"
  fi
  pm_refresh_once || return 1
  if pm_install "$pkg" && zram_generator_present; then
    return 0
  fi
  return 1
}

zram_show_failure_reason() {
  if ! have journalctl; then
    return 0
  fi
  local line
  log_error "Last journal lines for systemd-zram-setup@zram0.service:"
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    log_error "  $line"
  done < <(journalctl -u "systemd-zram-setup@zram0.service" -n 5 --no-pager 2>/dev/null || true)
}

zram_setup_generator() {
  zram_write_generator_config
  local changed="$WRITE_CHANGED"
  if ! is_systemd; then
    log_warn "systemd is not running; zram-generator config written but zram0 was not started"
    return 0
  fi
  run_cmd "Reload systemd manager configuration" systemctl daemon-reload || return 1

  if [ "$changed" -eq 1 ] && { is_zram_active || zram_device_exists; }; then
    log_info "Reconfiguring zram0 live: stopping the old swap first"
    run_cmd "Stop zram0 swap units" systemctl stop dev-zram0.swap "systemd-zram-setup@zram0.service" || true
    if is_zram_active; then
      run_cmd "Turn off zram0 swap" swapoff /dev/zram0 || true
    fi
    if [ -e /sys/block/zram0/reset ]; then
      if ! printf '1\n' >/sys/block/zram0/reset 2>/dev/null; then
        log_warn "Could not reset /sys/block/zram0; the new configuration applies on next reboot"
      fi
    fi
  fi

  if [ "$changed" -eq 0 ] && is_zram_active; then
    log_debug "zram0 is already active with the configured settings"
    return 0
  fi

  # dev-zram0.swap is the generated swap unit. Starting it pulls in
  # systemd-zram-setup@zram0.service (which formats zram0) and runs swapon.
  # Starting systemd-zram-setup@ on its own never activates swap.
  if ! run_cmd "Start dev-zram0.swap (format zram0 and enable swap)" systemctl start dev-zram0.swap; then
    log_error "dev-zram0.swap failed to start"
    zram_show_failure_reason
    return 1
  fi
  return 0
}

zram_install_zram_tools() {
  if have zramctl && [ -x /usr/sbin/zramswap ] && [ -f /etc/default/zramswap ]; then
    return 0
  fi
  if [ "$OS_FAMILY" != "debian" ]; then
    return 1
  fi
  pm_refresh_once || return 1
  if ! pm_install zram-tools; then
    return 1
  fi
  [ -f /etc/default/zramswap ] || return 1
  return 0
}

zram_setup_zram_tools() {
  local size_content="PERCENT=50"
  if [[ "$TEMPER_ZRAM_SIZE" =~ ^[0-9]+$ ]]; then
    size_content="SIZE=${TEMPER_ZRAM_SIZE}"
  fi
  write_config_file "/etc/default/zramswap" 0644 <<EOF
# Managed by temper - zram-tools configuration
ALGO=${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO}
${size_content}
PRIORITY=${TEMPER_ZRAM_PRIORITY}
EOF
  local changed="$WRITE_CHANGED"
  if ! is_systemd; then
    log_warn "systemd is not running; zram-tools config written but zramswap was not started"
    return 0
  fi
  run_cmd "Reload systemd manager configuration" systemctl daemon-reload || return 1
  if is_dry_run; then
    log_info "[dry-run] would enable and start zramswap.service"
    return 0
  fi
  if service_active zramswap.service; then
    if [ "$changed" -eq 1 ]; then
      if ! run_cmd "Restart zramswap.service" systemctl restart zramswap.service; then
        log_warn "zramswap could not be restarted live; new settings apply on next reboot"
      fi
    fi
  else
    run_cmd "Enable and start zramswap.service" systemctl enable --now zramswap.service || return 1
  fi
  return 0
}

zram_setup_native_unit() {
  local size_mb size_bytes ram_mb algo prio
  ram_mb=$(ram_total_mb)
  size_mb=$(zram_size_mb "$ram_mb")
  size_bytes=$((size_mb * 1024 * 1024))
  algo="${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO}"
  prio="$TEMPER_ZRAM_PRIORITY"

  write_config_file "/etc/modules-load.d/temper-zram.conf" 0644 <<'EOF'
# Managed by temper - load zram module at boot
zram
EOF

  write_config_file "/usr/local/sbin/temper-zram-setup" 0755 <<EOF
#!/bin/sh
# Managed by temper - native zram0 setup (zram-generator/zram-tools unavailable)
set -eu
ZRAM_DEV="/dev/zram0"
if swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq "\$ZRAM_DEV"; then
  exit 0
fi
modprobe zram
if [ -e /sys/block/zram0/reset ]; then
  echo 1 > /sys/block/zram0/reset 2>/dev/null || true
fi
if [ -e /sys/block/zram0/comp_algorithm ]; then
  echo "${algo}" > /sys/block/zram0/comp_algorithm 2>/dev/null || true
fi
echo "${size_bytes}" > /sys/block/zram0/disksize
mkswap "\$ZRAM_DEV" >/dev/null
swapon -p "${prio}" "\$ZRAM_DEV"
EOF

  write_config_file "/etc/systemd/system/temper-zram.service" 0644 <<'EOF'
# Managed by temper - native zram0 swap service
[Unit]
Description=temper ZRAM swap setup
After=local-fs.target
Before=swap.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/temper-zram-setup

[Install]
WantedBy=multi-user.target
EOF

  if ! is_systemd; then
    log_warn "systemd is not running; native zram unit written but not started"
    return 0
  fi
  run_cmd "Reload systemd manager configuration" systemctl daemon-reload || return 1
  if is_dry_run; then
    log_info "[dry-run] would enable and start temper-zram.service"
    return 0
  fi
  if service_active temper-zram.service; then
    log_debug "temper-zram.service already active"
  else
    run_cmd "Enable and start temper-zram.service" systemctl enable --now temper-zram.service || return 1
  fi
  return 0
}

setup_zram() {
  if ! is_true "$TEMPER_ZRAM"; then
    log_info "ZRAM disabled (TEMPER_ZRAM=0)"
    return 0
  fi
  zram_validate_settings || return 1
  zram_resolve_algorithm

  local method="${TEMPER_ZRAM_METHOD,,}"
  if [ -z "$method" ]; then
    method="auto"
  fi
  if [ "$method" != "auto" ] && [ "$method" != "generator" ] && [ "$method" != "zram-tools" ] && [ "$method" != "unit" ]; then
    log_error "Invalid TEMPER_ZRAM_METHOD '${TEMPER_ZRAM_METHOD}' (auto | generator | zram-tools | unit)"
    return 1
  fi

  if is_dry_run; then
    case "$method" in
      auto) log_info "[dry-run] would prefer zram-generator, falling back to zram-tools or a native systemd zram unit; config: size=${TEMPER_ZRAM_SIZE}, algo=${TEMPER_ZRAM_ALGO}, prio=${TEMPER_ZRAM_PRIORITY}" ;;
      generator) log_info "[dry-run] would install zram-generator and write /etc/systemd/zram-generator.conf" ;;
      zram-tools) log_info "[dry-run] would install zram-tools and write /etc/default/zramswap" ;;
      unit) log_info "[dry-run] would install native temper-zram.service" ;;
    esac
    return 0
  fi

  case "$method" in
    generator)
      if ! zram_install_generator; then
        log_error "zram-generator package is not available on this system"
        return 1
      fi
      zram_setup_generator || return 1
      log_ok "ZRAM configured with zram-generator (${TEMPER_ZRAM_SIZE}, ${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO})"
      ;;
    zram-tools)
      if ! zram_install_zram_tools; then
        log_error "zram-tools is not available on this system"
        return 1
      fi
      zram_setup_zram_tools || return 1
      log_ok "ZRAM configured with zram-tools (${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO})"
      ;;
    unit)
      zram_setup_native_unit || return 1
      log_ok "ZRAM configured with native systemd unit"
      ;;
    auto)
      if zram_install_generator; then
        zram_setup_generator || return 1
        log_ok "ZRAM configured with zram-generator (${TEMPER_ZRAM_SIZE}, ${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO})"
      elif zram_install_zram_tools; then
        log_warn "zram-generator unavailable; using zram-tools fallback"
        zram_setup_zram_tools || return 1
        log_ok "ZRAM configured with zram-tools (${ZRAM_ALGO_EFFECTIVE:-$TEMPER_ZRAM_ALGO})"
      else
        log_warn "zram-generator and zram-tools unavailable; using native systemd zram unit"
        zram_setup_native_unit || return 1
        log_ok "ZRAM configured with native systemd unit"
      fi
      ;;
  esac

  if is_zram_active; then
    log_ok "zram swap is active"
  elif zram_device_exists; then
    log_warn "zram0 device exists but is not active as swap yet (check: systemctl status systemd-zram-setup@zram0.service)"
  else
    log_warn "zram0 is not active yet; a reboot or service start may be required"
  fi
  return 0
}

# --- Optional emergency disk swapfile --------------------------------------
size_to_mb() {
  local s="${1:-}"
  if [[ "$s" =~ ^([0-9]+)G$ ]]; then
    printf '%s' "$((BASH_REMATCH[1] * 1024))"
  elif [[ "$s" =~ ^([0-9]+)M$ ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
  elif [[ "$s" =~ ^[0-9]+$ ]]; then
    printf '%s' "$s"
  else
    return 1
  fi
}

swapfile_persist_fstab() {
  local path="$1" prio="$2" tmp
  if [ ! -f /etc/fstab ]; then
    return 0
  fi
  tmp=$(mktemp "${TEMPER_TMPDIR}/fstab.XXXXXX")
  awk -v p="$path" -v line="${path} none swap sw,pri=${prio} 0 0" '
    BEGIN { done = 0 }
    $1 == p { if (!done) { print line; done = 1 } ; next }
    { print }
    END { if (!done) print line }
  ' /etc/fstab >"$tmp"
  write_config_file /etc/fstab 0644 <"$tmp"
  rm -f "$tmp"
}

setup_swapfile() {
  if ! is_true "$TEMPER_SWAPFILE"; then
    log_info "Fallback disk swapfile disabled (TEMPER_SWAPFILE=0)"
    return 0
  fi
  local path="$TEMPER_SWAPFILE_PATH"
  local size="$TEMPER_SWAPFILE_SIZE"
  local prio="$TEMPER_SWAPFILE_PRIORITY"
  local mb=""

  if [[ ! "$path" =~ ^/[A-Za-z0-9._/-]+$ ]] || [ "$path" = "/" ]; then
    log_error "Invalid TEMPER_SWAPFILE_PATH '${path}'"
    return 1
  fi
  if ! mb=$(size_to_mb "$size"); then
    log_error "Invalid TEMPER_SWAPFILE_SIZE '${size}' (use e.g. 2G, 512M or a MiB number)"
    return 1
  fi
  if [ "$mb" -lt 64 ]; then
    log_error "TEMPER_SWAPFILE_SIZE is too small (${size}); use at least 64M"
    return 1
  fi
  if ! valid_port "$prio"; then
    log_error "Invalid TEMPER_SWAPFILE_PRIORITY '${prio}'"
    return 1
  fi

  if is_dry_run; then
    log_info "[dry-run] would create/enable ${size} swapfile at ${path} (priority ${prio}) and persist it in /etc/fstab"
    return 0
  fi

  if swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq "$path"; then
    log_debug "Swapfile ${path} is already active"
  else
    if [ ! -f "$path" ]; then
      if have fallocate && fallocate -l "$size" "$path" 2>/dev/null; then
        log_info "Allocated ${size} swapfile at ${path}"
      else
        rm -f "$path"
        if ! run_cmd "Create ${size} swapfile at ${path}" dd if=/dev/zero of="$path" bs=1M count="$mb" status=none; then
          rm -f "$path"
          return 1
        fi
      fi
    fi
    chmod 0600 "$path"
    run_cmd "Format swapfile ${path}" mkswap "$path" || return 1
    run_cmd "Activate swapfile ${path} (priority ${prio})" swapon -p "$prio" "$path" || return 1
    log_ok "Swapfile ${path} activated (priority ${prio})"
  fi
  swapfile_persist_fstab "$path" "$prio"
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_memory_configure() {
  local choice="" val="" rc=0
  while true; do
    if ! choice=$(tui_hub "Memory settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." \
      "zram" "ZRAM swap ............ [$(tui_state "$TEMPER_ZRAM") | size: ${TEMPER_ZRAM_SIZE} | ${TEMPER_ZRAM_ALGO} | prio ${TEMPER_ZRAM_PRIORITY}]" \
      "swapfile" "Disk swapfile ........ [$(tui_state "$TEMPER_SWAPFILE") | ${TEMPER_SWAPFILE_SIZE} | priority ${TEMPER_SWAPFILE_PRIORITY}]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      zram)
        if ! tui_ask_bool TEMPER_ZRAM "ZRAM swap" \
          "Configure ZRAM swap (compressed RAM block device)? Recommended on VPS and cloud servers." \
          "$(tui_def_bool "$TEMPER_ZRAM")"; then
          return 1
        fi
        if ! is_true "$TEMPER_ZRAM"; then
          continue
        fi
        while true; do
          if ! val=$(tui_inputbox "ZRAM size" "ZRAM size in MiB or formula (zram-generator syntax).
Default: min(ram / 2, 4096)" "$TEMPER_ZRAM_SIZE"); then
            return 1
          fi
          if zram_size_valid "$val"; then
            TEMPER_ZRAM_SIZE="$val"
            break
          fi
          tui_msgbox "Invalid ZRAM size" "Use MiB (e.g. 2048), 'ram', 'ram / 2' or 'min(ram / 2, 4096)'."
        done
        if ! val=$(tui_menu "ZRAM compression" "Compression algorithm (a fallback is picked automatically when the kernel lacks it):" \
          "zstd" "zstd: best ratio/speed balance (recommended)" \
          "lz4" "lz4: fastest, lower compression ratio" \
          "lzo-rle" "lzo-rle: legacy compatibility"); then
          return 1
        fi
        TEMPER_ZRAM_ALGO="$val"
        while true; do
          if ! val=$(tui_inputbox "ZRAM priority" "Swap priority (higher than disk swap; disk swap uses a lower priority):" "$TEMPER_ZRAM_PRIORITY"); then
            return 1
          fi
          if valid_port "$val"; then
            TEMPER_ZRAM_PRIORITY="$val"
            break
          fi
          tui_msgbox "Invalid priority" "Enter a number between 1 and 65535."
        done
        ;;
      swapfile)
        rc=0
        tui_yesno "Emergency disk swapfile" \
          "Create a low-priority disk swapfile as a fallback?

Usually NOT needed when ZRAM is enabled (ZRAM priority is 100, swapfile priority is ${TEMPER_SWAPFILE_PRIORITY})." \
          "$(tui_def_bool "$TEMPER_SWAPFILE")" || rc=$?
        if [ "$rc" -eq 2 ]; then
          return 1
        fi
        if [ "$rc" -eq 0 ]; then
          TEMPER_SWAPFILE=1
          while true; do
            if ! val=$(tui_inputbox "Swapfile size" "Swapfile size (e.g. 2G, 512M):" "$TEMPER_SWAPFILE_SIZE"); then
              return 1
            fi
            if size_to_mb "$val" >/dev/null 2>&1; then
              TEMPER_SWAPFILE_SIZE="$val"
              break
            fi
            tui_msgbox "Invalid swapfile size" "Use a size such as 2G, 512M or a MiB number."
          done
          if ! val=$(tui_inputbox "Swapfile path" "Path for the swapfile:" "$TEMPER_SWAPFILE_PATH"); then
            return 1
          fi
          TEMPER_SWAPFILE_PATH="$val"
        else
          TEMPER_SWAPFILE=0
        fi
        ;;
    esac
  done
}

module_memory_summary() {
  printf '  ZRAM: %s (size=%s, algo=%s, priority=%s, method=%s)\n' \
    "$(tui_state "$TEMPER_ZRAM")" "$TEMPER_ZRAM_SIZE" "$TEMPER_ZRAM_ALGO" "$TEMPER_ZRAM_PRIORITY" "$TEMPER_ZRAM_METHOD"
  if is_true "$TEMPER_SWAPFILE"; then
    printf '  Emergency disk swapfile: yes (%s at %s, priority %s)\n' \
      "$TEMPER_SWAPFILE_SIZE" "$TEMPER_SWAPFILE_PATH" "$TEMPER_SWAPFILE_PRIORITY"
  else
    printf '  Emergency disk swapfile: no\n'
  fi
}

# --- Module entry point -----------------------------------------------------
module_memory_run() {
  local rc=0
  setup_zram || rc=1
  setup_swapfile || rc=1
  return "$rc"
}
