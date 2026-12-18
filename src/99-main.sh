# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 99-main.sh - CLI argument parser, interactive flow, dry-run summary,
#              execution runner and final verification report
# ---------------------------------------------------------------------------

CONFIG_SOURCE=""
SHOW_HELP=0
SHOW_VERSION=0
CLI_UNATTENDED=0
CLI_DRY_RUN=0
CLI_VERBOSE=0
PROXY_ACTION=""
PROXY_URL_ARG=""

usage() {
  cat <<'USAGE_EOF'
temper - set up, secure and tune a fresh Linux server

Works on Debian 12/13, Ubuntu 22.04/24.04+, RHEL 9+, AlmaLinux 9+,
Rocky Linux 9+ and Fedora.

Usage:
  sudo bash temper.sh [options]
  bash temper.sh [options]          # when you are already root

Quick start:
  # Normal run (sudo is installed) - pipe, do not use sudo bash <(curl ...)
  curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | sudo bash

  # Fresh root VPS where only wget is installed
  wget -qO- https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash

  # Very small image with neither curl nor wget
  apt-get update && apt-get install -y curl && curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash   # Debian/Ubuntu
  dnf install -y curl && curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash                         # RHEL/Rocky/Alma/Fedora

Options:
  -y, --unattended        Run without questions. Every setting comes from
                          TEMPER_* variables (or --config).
      --dry-run           Show what would happen and change nothing.
      --config <src>      Load settings from a shell file (local path or
                          http(s) URL). Default: $TEMPER_CONFIG_URL.
      --proxy-on [URL]    Turn the proxy on now (reuses the saved URL when
                          omitted) and exit. Works well over SSH.
      --proxy-off         Turn the proxy off now, keep the URL saved for later,
                          and exit.
      --no-state          Ignore the saved config for this run and do not save.
      --reset-state       Delete the saved config and start from defaults.
  -v, --verbose           Print debug lines.
  -h, --help              Show this help.
  -V, --version           Show the version.

What it can set up:
  1. proxy       Proxy for APT, DNF, shell, containers and proxychains4 (runs first)
  2. system      Updates, timezone, NTP, hostname, locale and the QEMU guest agent
  3. packages    Common tools, one lsd config for all users and shell aliases
  4. memory      ZRAM swap (zstd) and an optional emergency swapfile
  5. tuned       A tuned profile with TCP BBR/FQ and kernel network settings
  6. systemd     journald, manager timeouts and open-file limits
  7. ssh         Admin user, sudo, SSH keys and SSH hardening with lockout checks
  8. security    Firewall, fail2ban and automatic security updates
  9. containers  Docker CE, or Podman with the official Docker Compose

Settings:
  Every option is a TEMPER_* variable. Use --dry-run to see the full plan
  without touching the server. The README lists every variable.
  The last choices are saved in /etc/temper/config.conf (see --no-state).

Log:     /var/log/temper.log
Backup:  /var/backups/temper-<timestamp>/
License: AGPL-3.0-or-later
USAGE_EOF
}

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      -y | --unattended | --yes | --non-interactive) CLI_UNATTENDED=1 ;;
      --dry-run) CLI_DRY_RUN=1 ;;
      --config)
        if [ "$#" -lt 2 ]; then
          printf 'temper: --config requires a file path or URL\n' >&2
          exit 2
        fi
        CONFIG_SOURCE="$2"
        shift
        ;;
      --config=*) CONFIG_SOURCE="${1#*=}" ;;
      --proxy-on)
        PROXY_ACTION="on"
        if [ "$#" -ge 2 ] && [[ "$2" != -* ]]; then
          PROXY_URL_ARG="$2"
          shift
        fi
        ;;
      --proxy-on=*) PROXY_ACTION="on" ; PROXY_URL_ARG="${1#*=}" ;;
      --proxy-off) PROXY_ACTION="off" ;;
      --no-state) NO_STATE=1 ;;
      --reset-state)
        RESET_STATE=1
        NO_STATE=1
        ;;
      -v | --verbose) CLI_VERBOSE=1 ;;
      -h | --help) SHOW_HELP=1 ;;
      -V | --version) SHOW_VERSION=1 ;;
      --)
        shift
        break
        ;;
      *)
        printf 'temper: unknown option %s (use --help)\n' "$1" >&2
        exit 2
        ;;
    esac
    shift
  done
}

load_config_source() {
  local src="$CONFIG_SOURCE"
  if [ -z "$src" ]; then
    src="${TEMPER_CONFIG_URL:-}"
  fi
  [ -n "$src" ] || return 0
  local cfg_file=""
  local fetched=0
  case "$src" in
    http://* | https://*)
      local dl_rc=0
      cfg_file=$(mktemp "${TEMPER_TMPDIR}/temper-config.XXXXXX")
      if have curl; then
        curl -fsSL --retry 3 --connect-timeout 15 --max-time 60 -o "$cfg_file" "$src" 2>>"${LOG_FILE:-/dev/null}" || dl_rc=$?
      elif have wget; then
        wget -q --tries=3 --timeout=15 -O "$cfg_file" "$src" 2>>"${LOG_FILE:-/dev/null}" || dl_rc=$?
      else
        die "curl or wget is required to fetch --config / TEMPER_CONFIG_URL: ${src}"
      fi
      if [ "$dl_rc" -ne 0 ]; then
        rm -f "$cfg_file"
        die "Failed to download config from ${src} (exit ${dl_rc})"
      fi
      fetched=1
      ;;
    *)
      cfg_file="$src"
      if [ ! -r "$cfg_file" ]; then
        die "Config file is not readable: ${cfg_file}"
      fi
      ;;
  esac
  # shellcheck source=/dev/null
  if ! source "$cfg_file"; then
    if [ "$fetched" -eq 1 ]; then rm -f "$cfg_file"; fi
    die "Failed to load config from ${src}"
  fi
  if [ "$fetched" -eq 1 ]; then rm -f "$cfg_file"; fi
  log_info "Loaded configuration from ${src}"
  return 0
}

apply_cli_flags() {
  if is_true "${TEMPER_DRY_RUN:-0}"; then
    IS_DRY_RUN=1
  fi
  if [ "$CLI_DRY_RUN" -eq 1 ]; then
    IS_DRY_RUN=1
  fi
  TEMPER_DRY_RUN="$IS_DRY_RUN"
  if [ "$CLI_UNATTENDED" -eq 1 ]; then
    IS_UNATTENDED=1
  fi
  if [ "$CLI_VERBOSE" -eq 1 ]; then
    export TEMPER_VERBOSE=1
  fi
}

# --- Selection helpers ------------------------------------------------------
reset_selection() {
  SELECTED=()
  SELECTED_LIST=()
}

select_modules_from_list() {
  local raw="${1:-all}"
  local item
  reset_selection
  if [ "$raw" = "all" ] || [ -z "$raw" ]; then
    raw="proxy,system,packages,memory,tuned,systemd,ssh,security,containers"
  fi
  local -a items=()
  read -r -a items <<<"${raw//,/ }"
  for item in "${items[@]}"; do
    item="${item,,}"
    [ -n "$item" ] || continue
    if [ -z "${MODULE_LABELS[$item]:-}" ]; then
      log_warn "Unknown module in TEMPER_MODULES: '${item}' (ignored)"
      continue
    fi
    SELECTED["$item"]=1
  done
  for item in "${MODULE_ORDER[@]}"; do
    if [ "${SELECTED[$item]:-0}" = "1" ]; then
      SELECTED_LIST+=("$item")
    fi
  done
}

apply_checklist_selection() {
  local selected="$1"
  local tag
  reset_selection
  while IFS= read -r tag; do
    [ -n "$tag" ] || continue
    if [ -n "${MODULE_LABELS[$tag]:-}" ]; then
      SELECTED["$tag"]=1
    fi
  done <<<"$selected"
  for tag in "${MODULE_ORDER[@]}"; do
    if [ "${SELECTED[$tag]:-0}" = "1" ]; then
      SELECTED_LIST+=("$tag")
    fi
  done
}

init_interactive_selection() {
  local seed="${TEMPER_MODULES:-all}"
  if { [ "$seed" = "all" ] || [ -z "$seed" ]; } && [ -n "${TEMPER_LAST_MODULES:-}" ]; then
    seed="$TEMPER_LAST_MODULES"
  fi
  if [ -n "$seed" ] && [ "$seed" != "all" ]; then
    select_modules_from_list "$seed"
  else
    select_modules_from_list "system,packages,memory,tuned,systemd,ssh,security"
  fi
}

# --- System info & plan -----------------------------------------------------
build_system_info_text() {
  local mem_total mem_avail client
  mem_total=$(ram_total_mb)
  mem_avail=$(ram_available_mb)
  client=$(current_ssh_client_ip)
  [ -n "$client" ] || client="unknown (not an SSH session)"
  cat <<EOF
OS ............ ${OS_PRETTY_NAME:-${OS_NAME:-${OS_ID} ${OS_VERSION_ID}}}
Family ........ ${OS_FAMILY} (package manager: ${PKG_MGR:-unknown})
Kernel ........ $(uname -r)
Architecture .. ${ARCH} (${ARCH_RAW})
CPU ........... $(cpu_model | cut -c1-60) ($(cpu_cores) cores)
Memory ........ $(format_mb "$mem_total") total, $(format_mb "$mem_avail") available
Disk (/) ...... $(disk_root_summary)
Swap / ZRAM ... $(swap_summary)
Virtualization  $(virt_label)
SSH client IP . ${client}
EOF
}

show_system_info_screen() {
  tui_show_text_paged "temper - System information" "$(build_system_info_text)"
}


# Static dispatchers keep module wiring explicit and shellcheck-analyzable.
module_configure() {
  case "$1" in
    proxy) module_proxy_configure ;;
    system) module_system_configure ;;
    packages) module_packages_configure ;;
    memory) module_memory_configure ;;
    tuned) module_tuned_configure ;;
    systemd) module_systemd_configure ;;
    ssh) module_ssh_configure ;;
    security) module_security_configure ;;
    containers) module_containers_configure ;;
    *) return 1 ;;
  esac
}

module_summary() {
  case "$1" in
    proxy) module_proxy_summary ;;
    system) module_system_summary ;;
    packages) module_packages_summary ;;
    memory) module_memory_summary ;;
    tuned) module_tuned_summary ;;
    systemd) module_systemd_summary ;;
    ssh) module_ssh_summary ;;
    security) module_security_summary ;;
    containers) module_containers_summary ;;
    *) return 1 ;;
  esac
}

module_run() {
  case "$1" in
    proxy) module_proxy_run ;;
    system) module_system_run ;;
    packages) module_packages_run ;;
    memory) module_memory_run ;;
    tuned) module_tuned_run ;;
    systemd) module_systemd_run ;;
    ssh) module_ssh_run ;;
    security) module_security_run ;;
    containers) module_containers_run ;;
    *) return 1 ;;
  esac
}

build_plan_summary() {
  local out="" m s
  out+="OS: ${OS_PRETTY_NAME:-${OS_ID} ${OS_VERSION_ID}} | family=${OS_FAMILY} | pkg=${PKG_MGR} | kernel=$(uname -r) | arch=${ARCH}"$'\n'
  out+="Virtualization: $(virt_label) | hostname: $(hostname 2>/dev/null || printf 'unknown')"$'\n'
  out+="Log file: ${LOG_FILE}"$'\n'
  out+="Backup directory: ${BACKUP_ROOT}"$'\n\n'
  for m in "${MODULE_ORDER[@]}"; do
    if [ "${SELECTED[$m]:-0}" = "1" ]; then
      out+="[x] ${m}: ${MODULE_LABELS[$m]}"$'\n'
      s=$(module_summary "$m")
      if [ -n "$s" ]; then
        out+="${s}"$'\n'
      fi
    else
      out+="[ ] ${m}: skipped"$'\n'
    fi
  done
  printf '%s' "$out"
}

# --- Interactive flow -------------------------------------------------------
run_interactive() {
  tui_init
  show_system_info_screen
  init_interactive_selection
  local -a checklist_args=()
  local m state selected="" plan="" choice=""
  local cancelled=0

  while true; do
    checklist_args=()
    for m in "${MODULE_ORDER[@]}"; do
      if [ "${SELECTED[$m]:-0}" = "1" ]; then
        state="on"
      else
        state="off"
      fi
      checklist_args+=("$m" "${MODULE_LABELS[$m]}" "$state")
    done
    if ! selected=$(tui_checklist "temper - Select modules" \
      "Space toggles an item, Enter confirms. Choose which modules to run.
Disruptive options (distro upgrade, proxy, container runtime, disk swapfile) are disabled by default inside each module." \
      "${checklist_args[@]}"); then
      tui_msgbox "Cancelled" "No changes were made."
      return 1
    fi
    if [ -z "$selected" ] && [ "${#SELECTED_LIST[@]}" -eq 0 ]; then
      if tui_yesno "Nothing selected" "No modules are selected. Exit without making changes?" "yes"; then
        return 1
      fi
      continue
    fi
    apply_checklist_selection "$selected"
    if [ "${#SELECTED_LIST[@]}" -eq 0 ]; then
      if tui_yesno "Nothing selected" "No modules are selected. Exit without making changes?" "yes"; then
        return 1
      fi
      continue
    fi

    cancelled=0
    for m in "${SELECTED_LIST[@]}"; do
      if ! module_configure "$m"; then
        cancelled=1
        break
      fi
    done
    if [ "$cancelled" -eq 1 ]; then
      continue
    fi

    plan=$(build_plan_summary)
    tui_show_text_paged "temper - Execution plan" "${plan}"$'\n\nNothing has been changed yet.'
    if ! choice=$(tui_menu "temper - Confirm execution" "Review the execution plan shown above.\n\nChoose what to do next:" \
      "run" "Run the selected modules now" \
      "back" "Go back and change modules or settings" \
      "abort" "Abort without making any changes"); then
      tui_msgbox "Aborted" "No changes were made."
      return 1
    fi
    case "$choice" in
      run)
        state_save || true
        return 0
        ;;
      back) continue ;;
      abort)
        tui_msgbox "Aborted" "No changes were made."
        return 1
        ;;
    esac
  done
}

# --- Execution --------------------------------------------------------------
run_selected_modules() {
  local m rc=0
  if [ "${#SELECTED_LIST[@]}" -eq 0 ]; then
    log_warn "No modules selected"
    return 0
  fi
  for m in "${SELECTED_LIST[@]}"; do
    log_section "Module ${m}: ${MODULE_LABELS[$m]}"
    if module_run "$m"; then
      log_ok "Module '${m}' finished"
    else
      log_error "Module '${m}' reported errors (see above / ${LOG_FILE})"
      FAILED_MODULES+=("$m")
      rc=1
    fi
  done
  return "$rc"
}

# --- Verification report ----------------------------------------------------
report_row() {
  local status="$1"
  local label="$2"
  local detail="$3"
  local color="$C_GREEN"
  case "$status" in
    OK) color="$C_GREEN" ;;
    WARN) color="$C_YELLOW" ;;
    SKIP) color="$C_DIM" ;;
    FAIL) color="$C_RED" ;;
  esac
  printf '%s[%-4s]%s %-24s %s\n' "$color" "$status" "$C_RESET" "$label" "$detail"
  _log_plain "[$status] $label: $detail"
}

verification_report() {
  log_section "Verification & health report"
  printf '%s%-6s %-24s %s%s\n' "$C_BOLD" "STATUS" "CHECK" "LIVE STATE" "$C_RESET"
  printf '%s\n' "--------------------------------------------------------------------------------"

  report_row "OK" "Platform" "${OS_PRETTY_NAME:-${OS_ID} ${OS_VERSION_ID}} (${OS_FAMILY}, ${PKG_MGR}) | kernel $(uname -r) | ${ARCH}"
  report_row "OK" "Hostname" "$(hostname 2>/dev/null || printf 'unknown') | virt: $(virt_label)"

  # Timezone & NTP
  local tz="" ntp_state=""
  if is_systemd && have timedatectl; then
    tz=$(timedatectl show -p Timezone --value 2>/dev/null || true)
    ntp_state=$(timedatectl show -p NTPSynchronized --value 2>/dev/null || true)
  fi
  if [ -z "$tz" ] && [ -r /etc/timezone ]; then
    tz=$(head -n 1 /etc/timezone 2>/dev/null || true)
  fi
  [ -n "$tz" ] || tz="unknown"
  if [ -n "$ntp_state" ]; then
    report_row "OK" "Timezone / NTP" "timezone=${tz} | NTP synchronized=${ntp_state}"
  else
    report_row "SKIP" "Timezone / NTP" "timezone=${tz} | timedatectl unavailable (non-systemd environment)"
  fi

  # ZRAM & swap
  local zram_detail=""
  if have zramctl; then
    zram_detail=$(zramctl --noheadings --output NAME,ALGORITHM,DISKSIZE 2>/dev/null | awk 'NR == 1 { printf "%s algo=%s size=%.0fMiB", $1, $2, $3 / 1048576 }' || true)
  fi
  if is_zram_active; then
    report_row "OK" "ZRAM swap" "active: ${zram_detail:-$(swap_summary)}"
  elif zram_device_exists; then
    report_row "WARN" "ZRAM swap" "zram0 exists but is not active as swap (${zram_detail:-no zramctl})"
  else
    report_row "SKIP" "ZRAM swap" "no zram device active | swap: $(swap_summary)"
  fi
  report_row "OK" "Swap devices" "$(swap_summary)"

  # tuned
  if have tuned-adm; then
    local active_profile=""
    active_profile=$(tuned-adm active 2>/dev/null | sed -n 's/^Current active profile:[[:space:]]*//p' | head -n 1 || true)
    if [ -n "$active_profile" ]; then
      report_row "OK" "tuned" "active profile: ${active_profile}"
    else
      report_row "WARN" "tuned" "tuned-adm present but no active profile reported"
    fi
  else
    report_row "SKIP" "tuned" "tuned-adm not installed"
  fi

  # sysctl / BBR
  local cc="" qdisc="" swappiness="" rp_all=""
  if have sysctl; then
    cc=$(sysctl -n net.ipv4.tcp_congestion_control 2>/dev/null || true)
    qdisc=$(sysctl -n net.core.default_qdisc 2>/dev/null || true)
    swappiness=$(sysctl -n vm.swappiness 2>/dev/null || true)
    rp_all=$(sysctl -n net.ipv4.conf.all.rp_filter 2>/dev/null || true)
    if [ "$cc" = "bbr" ] && [ "$qdisc" = "fq" ]; then
      report_row "OK" "TCP BBR + FQ" "tcp_congestion_control=${cc} default_qdisc=${qdisc} swappiness=${swappiness:-?} rp_filter=${rp_all:-?}"
    else
      report_row "WARN" "TCP BBR + FQ" "tcp_congestion_control=${cc:-?} default_qdisc=${qdisc:-?} (expected bbr + fq) swappiness=${swappiness:-?}"
    fi
  else
    report_row "SKIP" "TCP BBR + FQ" "sysctl not available"
  fi
  local watches=""
  watches=$(sysctl -n fs.inotify.max_user_watches 2>/dev/null || true)
  report_row "OK" "inotify / file-max" "max_user_watches=${watches:-?}"

  # journald
  if [ -f /etc/systemd/journald.conf.d/99-temper.conf ]; then
    local jstate="configured"
    if is_systemd; then
      jstate=$(systemctl is-active systemd-journald 2>/dev/null || printf 'inactive')
    fi
    report_row "OK" "journald" "drop-in present | service: ${jstate}"
  else
    report_row "SKIP" "journald" "temper drop-in not present"
  fi

  # SSH
  local sshd_bin=""
  if have sshd; then sshd_bin="sshd"; elif [ -x /usr/sbin/sshd ]; then sshd_bin="/usr/sbin/sshd"; fi
  if [ -n "$sshd_bin" ]; then
    local ssh_test="failed" eff_port=""
    if "$sshd_bin" -t >/dev/null 2>&1; then ssh_test="ok"; fi
    eff_port=$("$sshd_bin" -T 2>/dev/null | awk '$1 == "port" { print $2; exit }' || true)
    [ -n "$eff_port" ] || eff_port="${SSH_PORT_EFFECTIVE:-22}"
    local listens="not detected"
    if have ss; then
      if ss -ltn 2>/dev/null | awk '{ print $4 }' | grep -Eq "[:.]${eff_port}$"; then
        listens="listening"
      fi
    fi
    if [ "$ssh_test" = "ok" ]; then
      report_row "OK" "SSH" "sshd -t ok | effective port ${eff_port} (${listens})"
    else
      report_row "FAIL" "SSH" "sshd -t failed - inspect /etc/ssh/sshd_config.d/99-temper-hardening.conf"
    fi
  else
    report_row "SKIP" "SSH" "sshd not installed"
  fi

  # Firewall
  if have ufw; then
    local ufw_line=""
    ufw_line=$(ufw status 2>/dev/null | head -n 1 || true)
    if [ "$ufw_line" = "Status: active" ]; then
      report_row "OK" "Firewall (ufw)" "active | SSH ${SSH_PORT_EFFECTIVE}/tcp allowed"
    else
      report_row "WARN" "Firewall (ufw)" "${ufw_line:-status unavailable}"
    fi
  elif have firewall-cmd; then
    if firewall-cmd --state >/dev/null 2>&1; then
      local fw_ports=""
      fw_ports=$(firewall-cmd --list-ports 2>/dev/null | tr '\n' ' ' || true)
      report_row "OK" "Firewall (firewalld)" "running | open ports: ${fw_ports:-none}"
    else
      report_row "WARN" "Firewall (firewalld)" "firewalld is not running"
    fi
  else
    report_row "SKIP" "Firewall" "no firewall tool installed"
  fi

  # fail2ban
  if have fail2ban-client; then
    if is_systemd && service_active fail2ban; then
      local jails=""
      jails=$(fail2ban-client status 2>/dev/null | sed -n 's/.*Jail list:[[:space:]]*//p' | head -n 1 || true)
      report_row "OK" "fail2ban" "active | jails: ${jails:-none}"
    elif [ -f /etc/fail2ban/jail.d/99-temper.local ]; then
      report_row "WARN" "fail2ban" "configured but service is not active"
    else
      report_row "SKIP" "fail2ban" "installed but not configured"
    fi
  else
    report_row "SKIP" "fail2ban" "fail2ban-client not installed"
  fi

  # Automatic security updates
  if [ "$OS_FAMILY" = "debian" ]; then
    if [ -f /etc/apt/apt.conf.d/52-temper-unattended-upgrades ]; then
      report_row "OK" "Auto security updates" "unattended-upgrades drop-in present"
    else
      report_row "SKIP" "Auto security updates" "not configured by temper"
    fi
  else
    if [ -f /etc/dnf/automatic.conf ]; then
      if grep -q '^upgrade_type[[:space:]]*=[[:space:]]*security' /etc/dnf/automatic.conf 2>/dev/null; then
        report_row "OK" "Auto security updates" "dnf-automatic security mode configured"
      else
        report_row "WARN" "Auto security updates" "/etc/dnf/automatic.conf present but not security-only"
      fi
    else
      report_row "SKIP" "Auto security updates" "not configured by temper"
    fi
  fi

  # Containers
  case "${TEMPER_CONTAINER_RUNTIME,,}" in
    docker)
      if have docker; then
        local dver="" dcver="" dstate="inactive"
        dver=$(docker --version 2>/dev/null | head -n 1 || true)
        dcver=$(docker compose version 2>/dev/null | head -n 1 || true)
        if is_systemd && service_active docker; then dstate="active"; fi
        if [ -n "$dcver" ]; then
          report_row "OK" "Docker CE" "${dver} | ${dcver} | service: ${dstate}"
        else
          report_row "WARN" "Docker CE" "${dver} | docker compose plugin unavailable | service: ${dstate}"
        fi
      else
        report_row "FAIL" "Docker CE" "docker binary not found"
      fi
      ;;
    podman)
      if have podman; then
        local pver="" compose_out="" docker_out="" compose_extra="" psock="inactive"
        pver=$(podman --version 2>/dev/null | head -n 1 || true)
        if have timeout; then
          compose_out=$(timeout 20 podman compose -v 2>&1 || true)
        else
          compose_out=$(podman compose -v 2>&1 || true)
        fi
        compose_out=$(printf '%s\n' "$compose_out" | grep -m1 'Docker Compose version' || true)
        if have docker; then
          if have timeout; then
            docker_out=$(timeout 20 docker compose -v 2>&1 || true)
          else
            docker_out=$(docker compose -v 2>&1 || true)
          fi
          docker_out=$(printf '%s\n' "$docker_out" | grep -m1 'Docker Compose version' || true)
          if [ -n "$docker_out" ]; then
            compose_extra=" | docker compose -v: ${docker_out}"
          fi
        fi
        if is_systemd && service_active podman.socket; then psock="active"; fi
        if [ -n "$compose_out" ]; then
          report_row "OK" "Podman + Compose" "${pver} | podman compose -v: ${compose_out}${compose_extra} | podman.socket: ${psock}"
        else
          report_row "WARN" "Podman + Compose" "${pver} | podman compose needs Podman 4.7+; use ${COMPOSE_BIN_EFFECTIVE:-docker-compose} directly (DOCKER_HOST=unix:///run/podman/podman.sock) | podman.socket: ${psock}"
        fi
      else
        report_row "FAIL" "Podman + Compose" "podman binary not found"
      fi
      ;;
    *)
      report_row "SKIP" "Containers" "runtime = none"
      ;;
  esac

  # lsd & aliases
  if have lsd; then
    local lver=""
    lver=$(lsd --version 2>/dev/null | head -n 1 || true)
    if [ -f "$LSD_CONFIG_CANONICAL" ]; then
      report_row "OK" "lsd" "${lver} | global config ${LSD_CONFIG_CANONICAL}"
    else
      report_row "WARN" "lsd" "${lver} | global config missing"
    fi
  else
    report_row "SKIP" "lsd" "not installed"
  fi
  if [ -f "${TEMPER_ALIASES_FILE:-/etc/profile.d/aliases.sh}" ]; then
    report_row "OK" "Global aliases" "${TEMPER_ALIASES_FILE:-/etc/profile.d/aliases.sh}"
  else
    report_row "SKIP" "Global aliases" "not deployed"
  fi

  # Reboot required
  local reboot_live=0
  if [ -f /var/run/reboot-required ]; then reboot_live=1; fi
  if have needs-restarting; then
    if ! needs-restarting -r >/dev/null 2>&1; then reboot_live=1; fi
  fi
  if [ "$reboot_live" -eq 1 ] || [ "$REBOOT_REQUIRED" -eq 1 ]; then
    report_row "WARN" "Reboot required" "yes - reboot manually during a maintenance window"
  else
    report_row "OK" "Reboot required" "no"
  fi

  printf '%s\n' "--------------------------------------------------------------------------------"
}

# --- Immediate proxy actions (--proxy-on / --proxy-off) ---------------------
handle_proxy_action() {
  case "$PROXY_ACTION" in
    on)
      if [ -n "$PROXY_URL_ARG" ]; then
        TEMPER_PROXY_URL="$PROXY_URL_ARG"
      fi
      if [ -z "${TEMPER_PROXY_URL:-}" ]; then
        log_error "--proxy-on needs a URL, or a saved TEMPER_PROXY_URL in $(state_file_path)"
        return 1
      fi
      if ! valid_proxy_url "$TEMPER_PROXY_URL"; then
        log_error "Invalid proxy URL: ${TEMPER_PROXY_URL}"
        return 1
      fi
      export TEMPER_PROXY_ENABLED=1
      module_proxy_run || return 1
      log_ok "Proxy is ON: $(proxy_badge_text)"
      if ! is_dry_run; then
        state_save || log_warn "Could not save the proxy setting"
      fi
      ;;
    off)
      proxy_remove_all || return 1
      export TEMPER_PROXY_ENABLED=0
      if ! is_dry_run; then
        state_save || log_warn "Could not save the proxy setting"
      fi
      log_ok "Proxy is OFF (the URL is still saved for --proxy-on)"
      log_info "Run this in your current shell to drop the proxy environment:
  unset http_proxy https_proxy all_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY"
      ;;
    *)
      log_error "Unknown proxy action '${PROXY_ACTION}'"
      return 1
      ;;
  esac
  return 0
}

# --- Main -------------------------------------------------------------------
main() {
  parse_args "$@"
  if [ "$SHOW_HELP" -eq 1 ]; then
    usage
    exit 0
  fi
  if [ "$SHOW_VERSION" -eq 1 ]; then
    printf '%s %s\n' "$TEMPER_PROGRAM" "$TEMPER_VERSION"
    exit 0
  fi

  init_runtime
  # Apply CLI flags once before logging so --dry-run never writes to
  # /var/log/temper.log (they are applied again after config/state load).
  apply_cli_flags
  init_logging
  detect_all
  if [ "$OS_FAMILY" = "unknown" ]; then
    die "Unsupported distribution '${OS_ID:-unknown}'. Supported: Debian/Ubuntu family and RHEL/Rocky/Alma/Fedora family."
  fi

  # Precedence: CLI flags > explicit env > --config > saved state > defaults.
  state_load
  load_config_source
  apply_explicit_env_overrides
  apply_cli_flags
  if [ "$NO_STATE" -eq 1 ]; then
    log_debug "Saved config disabled for this run"
  fi
  if [ "$RESET_STATE" -eq 1 ]; then
    state_reset
  fi

  if [ "$IS_UNATTENDED" -eq 0 ] && [ -z "$PROXY_ACTION" ] && [ ! -t 0 ]; then
    if ( : </dev/tty ) 2>/dev/null; then
      exec </dev/tty
    elif is_dry_run; then
      IS_UNATTENDED=1
      log_warn "stdin is not a TTY and /dev/tty is unavailable; continuing in unattended dry-run mode"
    else
      die "stdin is not a TTY and /dev/tty is unavailable; re-run with --unattended for non-interactive use"
    fi
  fi

  if [ "$(id -u)" -ne 0 ] && ! is_dry_run; then
    die "temper must be run as root (use sudo). Use --dry-run to preview without root."
  fi

  if [ -n "$PROXY_ACTION" ]; then
    handle_proxy_action
    exit $?
  fi

  log_section "temper ${TEMPER_VERSION} - ${OS_PRETTY_NAME:-${OS_ID} ${OS_VERSION_ID}}"
  log_info "Kernel $(uname -r) | arch ${ARCH} (${ARCH_RAW}) | virt $(virt_label) | pkg ${PKG_MGR}"
  if is_dry_run; then
    log_warn "DRY-RUN MODE: no system changes will be made"
  fi
  log_info "Log file: ${LOG_FILE}"
  BACKUP_ROOT="${TEMPER_BACKUP_DIR%/}/temper-${RUN_TS}"
  log_info "Backups (if any file changes): ${BACKUP_ROOT}"

  if [ "$IS_UNATTENDED" -eq 1 ]; then
    select_modules_from_list "${TEMPER_MODULES:-all}"
    log_info "Unattended mode: modules = ${SELECTED_LIST[*]:-none}"
    local plan=""
    plan=$(build_plan_summary)
    printf '\n%s\n' "$plan"
  else
    if ! run_interactive; then
      log_info "Aborted by user - no changes were made"
      exit 0
    fi
  fi

  local rc=0
  run_selected_modules || rc=1
  if [ "$IS_UNATTENDED" -eq 1 ] && ! is_dry_run && [ "$rc" -eq 0 ]; then
    state_save || true
  fi

  if is_dry_run; then
    log_section "Dry-run complete - no changes were made"
    if [ "${#FAILED_MODULES[@]}" -gt 0 ]; then
      log_error "Dry-run reported errors in modules: ${FAILED_MODULES[*]}"
      exit 1
    fi
    exit 0
  fi

  verification_report

  log_section "Summary"
  log_info "Selected modules: ${SELECTED_LIST[*]:-none}"
  if [ "$BACKUP_INITIALIZED" -eq 1 ]; then
    log_info "Backups of modified files: ${BACKUP_ROOT}"
  else
    log_info "No system files were modified (nothing to back up)"
  fi
  log_info "Full log: ${LOG_FILE}"
  if [ "$REBOOT_REQUIRED" -eq 1 ]; then
    log_warn "REBOOT REQUIRED: a kernel/glibc update or service restart needs a reboot (not performed automatically)"
  fi
  log_warn "IMPORTANT: keep this session open and verify a NEW SSH login (port ${SSH_PORT_EFFECTIVE:-${TEMPER_SSH_PORT:-22}}) in a second terminal before closing it."

  if [ "${#FAILED_MODULES[@]}" -gt 0 ]; then
    log_error "Modules with errors: ${FAILED_MODULES[*]}"
    exit 1
  fi
  if [ "$rc" -ne 0 ]; then
    log_error "temper finished with errors (exit ${rc})"
    exit "$rc"
  fi
  log_ok "temper completed successfully"
  exit 0
}

# Keep this as the very last line of the file. With piped input
# (curl ... | sudo bash) main() may reattach stdin to /dev/tty, and nothing
# after this call may still need to be read from stdin.
main "$@"
