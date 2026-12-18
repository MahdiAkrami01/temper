# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 20-system.sh - updates, smart distro-upgrade, hostname, timezone, NTP,
#                locale and QEMU guest agent
# ---------------------------------------------------------------------------

APT_NONINTERACTIVE=(env DEBIAN_FRONTEND=noninteractive)
APT_DPKG_OPTS=(-o Dpkg::Options::="--force-confdef" -o Dpkg::Options::="--force-confold")

# --- Updates ----------------------------------------------------------------
system_run_updates() {
  if ! is_true "$TEMPER_UPDATE"; then
    log_info "Package updates disabled (TEMPER_UPDATE=0)"
    return 0
  fi
  case "$PKG_MGR" in
    apt)
      run_cmd "Refresh APT package index" "${APT_NONINTERACTIVE[@]}" apt-get update ||
        return 1
      pm_mark_refreshed
      if is_true "$TEMPER_DISTRO_UPGRADE"; then
        run_cmd "Run APT full-upgrade (in-release distro sync)" "${APT_NONINTERACTIVE[@]}" \
          apt-get -y "${APT_DPKG_OPTS[@]}" full-upgrade || return 1
      else
        run_cmd "Apply APT package upgrades" "${APT_NONINTERACTIVE[@]}" \
          apt-get -y "${APT_DPKG_OPTS[@]}" upgrade || return 1
      fi
      if is_true "$TEMPER_CLEANUP"; then
        run_cmd "Remove orphaned APT packages" "${APT_NONINTERACTIVE[@]}" apt-get -y autoremove || return 1
        run_cmd "Clean APT package cache" "${APT_NONINTERACTIVE[@]}" apt-get -y autoclean || return 1
      fi
      ;;
    dnf)
      if is_true "$TEMPER_DISTRO_UPGRADE"; then
        run_cmd "Synchronize DNF distribution packages (distro-sync)" dnf -y distro-sync || return 1
      else
        run_cmd "Apply DNF package upgrades" dnf -y upgrade || return 1
      fi
      if is_true "$TEMPER_CLEANUP"; then
        run_cmd "Remove orphaned DNF packages" dnf -y autoremove || return 1
        run_cmd "Clean DNF package cache" dnf -y clean all || return 1
      fi
      ;;
    *)
      log_error "No supported package manager found"
      return 1
      ;;
  esac
  return 0
}

system_major_release_hint() {
  log_info "Current OS: ${OS_PRETTY_NAME:-${OS_ID} ${OS_VERSION_ID}} (family=${OS_FAMILY})"
  log_info "Major-release upgrades are never automated; only in-release updates are applied safely."
  if [ "$OS_FAMILY" = "debian" ] && have do-release-upgrade; then
    log_info "Ubuntu's do-release-upgrade is available - run it manually after reviewing release notes"
  fi
}

check_reboot_required() {
  local need=0
  if [ -f /var/run/reboot-required ]; then
    need=1
  fi
  if have needs-restarting; then
    if ! needs-restarting -r >/dev/null 2>&1; then
      need=1
    fi
  fi
  if [ "$need" -eq 1 ]; then
    set_reboot_required
    log_warn "A reboot is required to finish kernel/glibc updates (never rebooted automatically)"
  else
    log_info "No reboot required after updates"
  fi
  return 0
}

# --- Timezone ---------------------------------------------------------------
system_timezone() {
  local tz="${TEMPER_TIMEZONE:-}"
  if [ -z "$tz" ]; then
    log_info "Timezone unchanged (TEMPER_TIMEZONE is empty)"
    return 0
  fi
  if [[ ! "$tz" =~ ^[A-Za-z0-9_+/-]+$ ]]; then
    log_error "Invalid timezone name '${tz}'"
    return 1
  fi
  if is_systemd && have timedatectl; then
    local cur=""
    cur=$(timedatectl show -p Timezone --value 2>/dev/null || true)
    if [ "$cur" = "$tz" ]; then
      log_debug "Timezone already set to ${tz}"
      return 0
    fi
    if ! timedatectl list-timezones 2>/dev/null | grep -Fxq "$tz"; then
      log_error "Unknown timezone '${tz}'"
      return 1
    fi
    run_cmd "Set timezone to ${tz}" timedatectl set-timezone "$tz"
    return $?
  fi
  if [ ! -f "/usr/share/zoneinfo/${tz}" ]; then
    if is_dry_run; then
      log_info "[dry-run] would install tzdata and link /etc/localtime -> /usr/share/zoneinfo/${tz}"
      return 0
    fi
    if ! pkg_is_installed tzdata; then
      pm_refresh_once || return 1
      pm_install tzdata || {
        log_error "Cannot set timezone '${tz}': tzdata is not installed"
        return 1
      }
    fi
    if [ ! -f "/usr/share/zoneinfo/${tz}" ]; then
      log_error "Unknown timezone '${tz}': /usr/share/zoneinfo/${tz} not found"
      return 1
    fi
  fi
  if is_dry_run; then
    log_info "[dry-run] would link /etc/localtime -> /usr/share/zoneinfo/${tz}"
    return 0
  fi
  backup_file /etc/localtime
  ln -sfn "/usr/share/zoneinfo/${tz}" /etc/localtime
  write_config_file /etc/timezone 0644 <<<"$tz"
  log_ok "Timezone set to ${tz} (non-systemd fallback)"
  return 0
}

# --- NTP --------------------------------------------------------------------
system_enable_first_unit() {
  local u
  for u in "$@"; do
    if systemctl list-unit-files --no-legend "${u}.service" 2>/dev/null | grep -q "^${u}\.service"; then
      service_enable_now "${u}.service"
      return $?
    fi
  done
  return 1
}

system_ntp() {
  if ! is_true "$TEMPER_NTP"; then
    log_info "NTP configuration disabled (TEMPER_NTP=0)"
    return 0
  fi
  if ! is_systemd; then
    log_warn "systemd is not running; cannot manage the NTP service"
    return 0
  fi
  local unit_found=0
  if pkg_is_installed chrony || have chronyd; then
    if system_enable_first_unit chronyd chrony; then
      unit_found=1
    fi
  fi
  if [ "$unit_found" -eq 0 ]; then
    if system_enable_first_unit systemd-timesyncd; then
      unit_found=1
    fi
  fi
  if [ "$unit_found" -eq 0 ]; then
    log_info "No NTP daemon found; installing chrony"
    if pm_install chrony; then
      if system_enable_first_unit chronyd chrony; then
        unit_found=1
      fi
    fi
  fi
  if [ "$unit_found" -eq 0 ]; then
    log_warn "Could not enable an NTP daemon"
    return 1
  fi
  if have timedatectl; then
    if ! run_cmd "Enable systemd NTP synchronization" timedatectl set-ntp true; then
      log_warn "timedatectl set-ntp true failed; NTP daemon was enabled directly"
    fi
  fi
  log_ok "Time synchronization enabled"
  return 0
}

# --- Hostname & /etc/hosts --------------------------------------------------
system_hostname() {
  local h="${TEMPER_HOSTNAME:-}"
  if [ -z "$h" ]; then
    log_info "Hostname unchanged (TEMPER_HOSTNAME is empty)"
    return 0
  fi
  if ! valid_hostname "$h"; then
    log_error "Invalid hostname '${h}' (letters, digits and hyphens only)"
    return 1
  fi
  local cur=""
  cur=$(hostname 2>/dev/null || true)
  if [ "$cur" = "$h" ]; then
    log_debug "Hostname already set to ${h}"
  elif is_systemd && have hostnamectl; then
    run_cmd "Set hostname to ${h}" hostnamectl set-hostname "$h" || return 1
  else
    write_config_file /etc/hostname 0644 <<<"$h"
    if is_dry_run; then
      log_info "[dry-run] would set runtime hostname to ${h}"
    else
      run_cmd "Set runtime hostname to ${h}" hostname "$h" || return 1
    fi
  fi

  if is_dry_run; then
    log_info "[dry-run] would ensure 127.0.1.1 ${h} in /etc/hosts"
    return 0
  fi
  local hosts="/etc/hosts"
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/hosts.XXXXXX")
  if [ -f "$hosts" ]; then
    awk -v h="$h" '
      BEGIN { done = 0 }
      /^[[:space:]]*127\.0\.1\.1[[:space:]]/ && !done { print "127.0.1.1\t" h; done = 1; next }
      { print }
      END { if (!done) print "127.0.1.1\t" h }
    ' "$hosts" >"$tmp"
  else
    printf '127.0.0.1\tlocalhost\n127.0.1.1\t%s\n' "$h" >"$tmp"
  fi
  backup_file "$hosts"
  cat "$tmp" >"$hosts"
  selinux_relabel_path "$hosts"
  rm -f "$tmp"
  log_info "Ensured /etc/hosts maps 127.0.1.1 to ${h}"
  return 0
}

# --- Locale -----------------------------------------------------------------
system_locale() {
  local loc="${TEMPER_LOCALE:-}"
  if [ -z "$loc" ]; then
    log_info "Locale unchanged (TEMPER_LOCALE is empty)"
    return 0
  fi
  if [[ ! "$loc" =~ ^[A-Za-z0-9_]+(\.[A-Za-z0-9-]+)?$ ]]; then
    log_error "Invalid locale '${loc}'"
    return 1
  fi
  local lang="${loc%%.*}"
  local charset="UTF-8"
  if [[ "$loc" == *.* ]]; then
    charset="${loc#*.}"
  fi
  local norm="${lang}.${charset}"
  local charset_norm="${charset//-/}"
  local locale_present=0

  if locale -a 2>/dev/null | grep -Eiq "^${lang}\.${charset_norm}(@|$)"; then
    locale_present=1
  fi

  if [ "$OS_FAMILY" = "debian" ]; then
    if ! have locale-gen; then
      pm_install locales || {
        log_warn "Could not install locales; skipping locale setup"
        return 1
      }
    fi
    if [ -f /etc/locale.gen ]; then
      local tmp
      tmp=$(mktemp "${TEMPER_TMPDIR}/localegen.XXXXXX")
      awk -v lang="$lang" -v cs="$charset" '
        BEGIN { done = 0; l = tolower(lang); c = tolower(cs) }
        {
          raw = $0
          line = tolower(raw)
          if (!done && line ~ ("^[[:space:]]*#?[[:space:]]*" l "[[:space:]]+" c "([[:space:]]|$)")) {
            sub(/^[[:space:]]*#[[:space:]]*/, "", raw)
            print raw
            done = 1
            next
          }
          print
        }
        END { if (!done) print lang " " cs }
      ' /etc/locale.gen >"$tmp"
      write_config_file /etc/locale.gen 0644 <"$tmp"
      rm -f "$tmp"
    fi
    if [ "$locale_present" -eq 0 ]; then
      run_cmd "Generate locale ${norm}" locale-gen "$norm" || return 1
    fi
    write_config_file /etc/default/locale 0644 <<EOF
# Managed by temper - system locale
LANG=${norm}
EOF
  else
    if [ "$locale_present" -eq 0 ]; then
      if have localedef; then
        run_cmd "Generate locale ${norm}" localedef -i "$lang" -f "$charset" "$norm" || {
          log_warn "localedef failed for ${norm}; continuing"
        }
      else
        log_warn "localedef not found; cannot generate ${norm}"
      fi
    fi
    write_config_file /etc/locale.conf 0644 <<EOF
# Managed by temper - system locale
LANG=${norm}
EOF
  fi
  log_ok "Locale configured: ${norm}"
  return 0
}

# --- QEMU guest agent -------------------------------------------------------
system_qemu_agent() {
  local mode="${TEMPER_QEMU_AGENT,,}"
  case "$mode" in
    no | 0 | false | off)
      log_info "QEMU guest agent disabled"
      return 0
      ;;
    yes | 1 | true | on) ;;
    auto | "")
      if [ "$IS_KVM" -ne 1 ]; then
        log_info "KVM/QEMU not detected; skipping qemu-guest-agent"
        return 0
      fi
      ;;
    *)
      log_warn "Unknown TEMPER_QEMU_AGENT value '${TEMPER_QEMU_AGENT}'"
      return 1
      ;;
  esac
  if ! pkg_is_installed qemu-guest-agent; then
    if ! pm_install qemu-guest-agent; then
      log_warn "Could not install qemu-guest-agent"
      return 1
    fi
  fi
  if is_systemd && systemctl list-unit-files --no-legend qemu-guest-agent.service 2>/dev/null | grep -q '^qemu-guest-agent\.service'; then
    local qga_state=""
    qga_state=$(systemctl is-enabled qemu-guest-agent.service 2>/dev/null || true)
    case "$qga_state" in
      static | indirect)
        # Debian ships this as a static udev-activated unit with no [Install]
        # section, so `enable` only prints a warning. Starting it is enough.
        run_cmd "Start qemu-guest-agent.service (${qga_state} unit, no enable needed)" systemctl start qemu-guest-agent.service
        ;;
      *)
        service_enable_now qemu-guest-agent.service
        ;;
    esac
  else
    log_debug "qemu-guest-agent.service unit not available"
  fi
  if [ -e /dev/virtio-ports/org.qemu.guest_agent.0 ]; then
    log_ok "QEMU guest agent installed; virtio-serial channel detected"
  else
    log_info "QEMU guest agent installed (virtio-serial channel not visible in this environment)"
  fi
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_system_configure() {
  local choice="" val="" cur_host="" qdef="" rc=0
  while true; do
    if ! choice=$(tui_hub "System settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue to accept everything." \
      "updates" "Updates & cleanup .... [updates: $(tui_state "$TEMPER_UPDATE") | distro-upgrade: $(tui_state "$TEMPER_DISTRO_UPGRADE") | cleanup: $(tui_state "$TEMPER_CLEANUP")]" \
      "timezone" "Timezone & NTP ....... [${TEMPER_TIMEZONE:-unchanged} | NTP: $(tui_state "$TEMPER_NTP")]" \
      "hostname" "Hostname ............. [${TEMPER_HOSTNAME:-unchanged}]" \
      "locale" "Locale ............... [${TEMPER_LOCALE:-unchanged}]" \
      "qemu" "QEMU guest agent ..... [${TEMPER_QEMU_AGENT}]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      updates)
        if ! tui_ask_bool TEMPER_UPDATE "System updates" \
          "Apply standard package updates (upgrade) and cleanup?" "$(tui_def_bool "$TEMPER_UPDATE")"; then
          return 1
        fi
        if ! tui_ask_bool TEMPER_DISTRO_UPGRADE "Smart distro upgrade" \
          "Run a deeper in-release upgrade?

- Debian/Ubuntu: apt full-upgrade
- RHEL/Rocky/Alma/Fedora: dnf distro-sync

This handles kernel and dependency transitions safely within the current
release. Major-release jumps are never automated." "$(tui_def_bool "$TEMPER_DISTRO_UPGRADE")"; then
          return 1
        fi
        if ! tui_ask_bool TEMPER_CLEANUP "Cleanup" \
          "Remove orphaned packages and clean package caches after updating?" "$(tui_def_bool "$TEMPER_CLEANUP")"; then
          return 1
        fi
        ;;
      timezone)
        while true; do
          if ! val=$(tui_inputbox "Timezone" "IANA timezone (e.g. UTC, Europe/Berlin, America/New_York).
Leave empty to keep the current timezone." "$TEMPER_TIMEZONE"); then
            return 1
          fi
          if [ -z "$val" ] || [[ "$val" =~ ^[A-Za-z0-9_+/-]+$ ]]; then
            TEMPER_TIMEZONE="$val"
            break
          fi
          tui_msgbox "Invalid timezone" "Timezone '${val}' contains invalid characters."
        done
        if ! tui_ask_bool TEMPER_NTP "NTP time sync" \
          "Enable NTP time synchronization (chrony or systemd-timesyncd)?" "$(tui_def_bool "$TEMPER_NTP")"; then
          return 1
        fi
        ;;
      hostname)
        cur_host=$(hostname 2>/dev/null || true)
        while true; do
          if ! val=$(tui_inputbox "Hostname" "System hostname (leave empty to keep current hostname '${cur_host}')." "$TEMPER_HOSTNAME"); then
            return 1
          fi
          if [ -z "$val" ] || valid_hostname "$val"; then
            TEMPER_HOSTNAME="$val"
            break
          fi
          tui_msgbox "Invalid hostname" "Hostnames may contain letters, digits and hyphens only (max 63 characters)."
        done
        ;;
      locale)
        while true; do
          if ! val=$(tui_inputbox "Locale" "UTF-8 locale to generate (leave empty to skip)." "$TEMPER_LOCALE"); then
            return 1
          fi
          if [ -z "$val" ] || [[ "$val" =~ ^[A-Za-z0-9_]+(\.[A-Za-z0-9-]+)?$ ]]; then
            TEMPER_LOCALE="$val"
            break
          fi
          tui_msgbox "Invalid locale" "Locale must look like en_US.UTF-8 (letters, digits, underscore, optional .charset)."
        done
        ;;
      qemu)
        if [ "$IS_KVM" -eq 1 ]; then
          case "${TEMPER_QEMU_AGENT,,}" in
            no | 0 | false | off) qdef="no" ;;
            *) qdef="yes" ;;
          esac
          rc=0
          tui_yesno "QEMU guest agent" \
            "KVM/QEMU virtualization detected ($(virt_label)).

Install and enable qemu-guest-agent for graceful shutdown, snapshots and guest IP reporting?" \
            "$qdef" || rc=$?
          if [ "$rc" -eq 2 ]; then
            return 1
          fi
          if [ "$rc" -eq 0 ]; then
            TEMPER_QEMU_AGENT="yes"
          else
            TEMPER_QEMU_AGENT="no"
          fi
        else
          tui_msgbox "QEMU guest agent" "No KVM/QEMU virtualization detected on this system ($(virt_label)), so the guest agent is not needed."
        fi
        ;;
    esac
  done
}

module_system_summary() {
  printf '  Updates: %s | distro-upgrade: %s | cleanup: %s\n' \
    "$(tui_state "$TEMPER_UPDATE")" "$(tui_state "$TEMPER_DISTRO_UPGRADE")" "$(tui_state "$TEMPER_CLEANUP")"
  printf '  Timezone: %s | NTP: %s | locale: %s\n' \
    "${TEMPER_TIMEZONE:-<unchanged>}" "$(tui_state "$TEMPER_NTP")" "${TEMPER_LOCALE:-<unchanged>}"
  printf '  Hostname: %s\n' "${TEMPER_HOSTNAME:-<unchanged>}"
  printf '  QEMU guest agent: %s (detected virt: %s)\n' "$TEMPER_QEMU_AGENT" "$(virt_label)"
}

# --- Module entry point -----------------------------------------------------
module_system_run() {
  local rc=0
  system_run_updates || rc=1
  system_major_release_hint
  check_reboot_required || true
  system_timezone || rc=1
  system_ntp || rc=1
  system_hostname || rc=1
  system_locale || rc=1
  system_qemu_agent || rc=1
  return "$rc"
}
