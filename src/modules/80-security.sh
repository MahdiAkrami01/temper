# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 80-security.sh - firewall (ufw / firewalld + Docker awareness),
#                  fail2ban (systemd backend + nftables) and unattended
#                  security updates
# ---------------------------------------------------------------------------

declare -a FIREWALL_EXTRA_PORTS=()

firewall_parse_ports() {
  FIREWALL_EXTRA_PORTS=()
  local raw="${TEMPER_FIREWALL_PORTS:-}"
  [ -n "$raw" ] || return 0
  local -a items=()
  local item portpart start end
  read -r -a items <<<"${raw//,/ }"
  for item in "${items[@]}"; do
    item=$(trim "$item")
    [ -n "$item" ] || continue
    if ! valid_firewall_port "$item"; then
      log_error "Invalid firewall port entry '${item}' (expected e.g. 80/tcp, 443/udp, 8080, 9000:9010/tcp)"
      return 1
    fi
    portpart="${item%%/*}"
    if [[ "$portpart" == *:* ]]; then
      start="${portpart%%:*}"
      end="${portpart#*:}"
      if ! valid_port "$start" || ! valid_port "$end" || [ "$start" -gt "$end" ]; then
        log_error "Invalid firewall port range '${item}'"
        return 1
      fi
    else
      if ! valid_port "$portpart"; then
        log_error "Invalid firewall port '${item}'"
        return 1
      fi
    fi
    FIREWALL_EXTRA_PORTS+=("${item}")
  done
  return 0
}

# --- Firewall ---------------------------------------------------------------
firewall_install_tool() {
  local pkg=""
  if [ "$OS_FAMILY" = "debian" ]; then
    pkg="ufw"
  else
    pkg="firewalld"
  fi
  if pkg_is_installed "$pkg"; then
    return 0
  fi
  pm_refresh_once || return 1
  if ! pm_install "$pkg"; then
    log_error "Could not install firewall package: ${pkg}"
    return 1
  fi
  return 0
}

firewall_configure_ufw() {
  run_cmd "Set UFW default policy: deny incoming" ufw default deny incoming || return 1
  run_cmd "Set UFW default policy: allow outgoing" ufw default allow outgoing || return 1
  # Always allow SSH BEFORE enabling the firewall.
  run_cmd "Allow SSH port ${SSH_PORT_EFFECTIVE}/tcp in UFW" ufw allow "${SSH_PORT_EFFECTIVE}/tcp" || return 1
  local p
  for p in "${FIREWALL_EXTRA_PORTS[@]}"; do
    run_cmd "Allow ${p} in UFW" ufw allow "$p" || return 1
  done
  run_cmd "Enable UFW firewall" ufw --force enable || return 1
  log_ok "UFW enabled (SSH ${SSH_PORT_EFFECTIVE}/tcp allowed; extra ports: ${FIREWALL_EXTRA_PORTS[*]:-none})"
  return 0
}

firewall_configure_firewalld() {
  if ! is_systemd; then
    log_warn "systemd is not running (container/chroot); firewalld configuration skipped"
    return 0
  fi
  run_cmd "Enable and start firewalld" systemctl enable --now firewalld || return 1
  local zone=""
  zone=$(firewall-cmd --get-default-zone 2>/dev/null || printf 'public')
  [ -n "$zone" ] || zone="public"

  # Open the SSH port immediately at runtime before changing anything else.
  run_cmd "Allow SSH port ${SSH_PORT_EFFECTIVE}/tcp in firewalld (runtime)" firewall-cmd --zone="$zone" --add-port="${SSH_PORT_EFFECTIVE}/tcp" || return 1
  run_cmd "Set firewalld zone ${zone} target to default (deny incoming unless allowed)" \
    firewall-cmd --permanent --zone="$zone" --set-target=default || return 1
  # Remove broad default services so only explicit ports stay reachable.
  firewall-cmd --permanent --zone="$zone" --remove-service=ssh >>"$LOG_FILE" 2>&1 || true
  firewall-cmd --permanent --zone="$zone" --remove-service=cockpit >>"$LOG_FILE" 2>&1 || true
  run_cmd "Allow SSH port ${SSH_PORT_EFFECTIVE}/tcp in firewalld (permanent)" \
    firewall-cmd --permanent --zone="$zone" --add-port="${SSH_PORT_EFFECTIVE}/tcp" || return 1
  local p
  for p in "${FIREWALL_EXTRA_PORTS[@]}"; do
    run_cmd "Allow ${p} in firewalld" firewall-cmd --permanent --zone="$zone" --add-port="$p" || return 1
  done
  run_cmd "Reload firewalld" firewall-cmd --reload || return 1
  log_ok "firewalld enabled (zone ${zone}; SSH ${SSH_PORT_EFFECTIVE}/tcp allowed; extra ports: ${FIREWALL_EXTRA_PORTS[*]:-none})"
  return 0
}

firewall_configure() {
  if ! is_true "$TEMPER_FIREWALL"; then
    log_info "Firewall configuration disabled (TEMPER_FIREWALL=0)"
    return 0
  fi
  firewall_parse_ports || return 1
  if is_dry_run; then
    local tool="ufw"
    if [ "$OS_FAMILY" != "debian" ]; then tool="firewalld"; fi
    log_info "[dry-run] would install/configure ${tool}: default deny incoming, allow outgoing, allow SSH ${SSH_PORT_EFFECTIVE}/tcp + extra ports (${FIREWALL_EXTRA_PORTS[*]:-none}), then enable"
    return 0
  fi
  firewall_install_tool || return 1
  if [ "$OS_FAMILY" = "debian" ]; then
    firewall_configure_ufw || return 1
  else
    firewall_configure_firewalld || return 1
  fi
  return 0
}

# Optional DOCKER-USER guard: Docker publishes container ports via DNAT/FORWARD
# and bypasses UFW/INPUT filtering. This installs a persistent oneshot unit that
# rebuilds DOCKER-USER so only established/related traffic and container/loopback
# interfaces are accepted; unsolicited inbound traffic to published ports drops.
firewall_configure_docker_protection() {
  if ! is_true "$TEMPER_FIREWALL_DOCKER_PROTECT"; then
    return 0
  fi
  if [ "${TEMPER_CONTAINER_RUNTIME:-none}" != "docker" ]; then
    log_info "Docker runtime not selected; skipping DOCKER-USER protection"
    return 0
  fi
  local script="/usr/local/sbin/temper-docker-firewall.sh"
  local unit="/etc/systemd/system/temper-docker-firewall.service"

  write_config_file "$script" 0755 <<'EOF'
#!/bin/sh
# Managed by temper - restrict unsolicited inbound traffic to Docker published ports.
# Rebuilds the DOCKER-USER chain; containers keep outbound and inter-container access.
set -eu
if ! command -v iptables >/dev/null 2>&1; then
  echo "temper-docker-firewall: iptables not found" >&2
  exit 1
fi
iptables -w -N DOCKER-USER 2>/dev/null || true
iptables -w -F DOCKER-USER
iptables -w -A DOCKER-USER -m conntrack --ctstate RELATED,ESTABLISHED -j RETURN
iptables -w -A DOCKER-USER -i lo -j RETURN
iptables -w -A DOCKER-USER -i docker0 -j RETURN
iptables -w -A DOCKER-USER -i br-+ -j RETURN
iptables -w -A DOCKER-USER -j DROP
EOF

  write_config_file "$unit" 0644 <<'EOF'
# Managed by temper - DOCKER-USER inbound protection
[Unit]
Description=temper DOCKER-USER inbound protection for published container ports
After=docker.service
Requires=docker.service
PartOf=docker.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/temper-docker-firewall.sh

[Install]
WantedBy=multi-user.target
EOF

  if is_dry_run; then
    log_info "[dry-run] would enable temper-docker-firewall.service (DOCKER-USER guard applied once Docker is running)"
    return 0
  fi
  if ! is_systemd; then
    log_warn "systemd is not running; DOCKER-USER guard unit written but not enabled"
    return 0
  fi
  run_cmd "Reload systemd manager configuration" systemctl daemon-reload || return 1
  if systemctl list-unit-files --no-legend docker.service 2>/dev/null | grep -q '^docker\.service'; then
    run_cmd "Enable temper-docker-firewall.service" systemctl enable temper-docker-firewall.service || return 1
    if service_active docker.service; then
      run_cmd "Start temper-docker-firewall.service" systemctl start temper-docker-firewall.service || log_warn "DOCKER-USER guard could not start yet; it will start after Docker"
    else
      log_info "Docker is installed but not running; DOCKER-USER guard will start with Docker"
    fi
  else
    log_info "Docker CE is not installed yet; temper-docker-firewall.service will be enabled after Docker installation"
  fi
  return 0
}

# --- Fail2ban ---------------------------------------------------------------
fail2ban_install() {
  if pkg_is_installed fail2ban; then
    return 0
  fi
  pm_refresh_once || return 1
  if pm_install fail2ban; then
    return 0
  fi
  if [ "$OS_FAMILY" = "rhel" ] && is_true "$TEMPER_EPEL_ON_RHEL"; then
    log_info "fail2ban is not in the base RedHat repositories; installing EPEL and retrying"
    if pm_install epel-release && pm_install fail2ban; then
      return 0
    fi
  fi
  return 1
}

fail2ban_ensure_nftables() {
  if have nft || pkg_is_installed nftables; then
    return 0
  fi
  pm_refresh_once || true
  if pm_install nftables; then
    return 0
  fi
  log_warn "Could not install nftables; fail2ban may fall back to iptables"
  return 1
}

fail2ban_effective_banaction() {
  local want="${TEMPER_FAIL2BAN_BANACTION:-auto}"
  if [ "$want" = "auto" ] || [ -z "$want" ]; then
    if is_dry_run || have nft || [ -x /usr/sbin/nft ] || [ -x /usr/bin/nft ]; then
      printf 'nftables-multiport'
    else
      printf 'iptables-multiport'
    fi
    return 0
  fi
  if [[ ! "$want" =~ ^[A-Za-z0-9_-]+$ ]]; then
    return 1
  fi
  printf '%s' "$want"
  return 0
}

fail2ban_build_ignoreip() {
  local result="127.0.0.1/8 ::1"
  local extra_ignores="${TEMPER_FAIL2BAN_IGNOREIP:-}"
  local ip="" mode="${TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT,,}"
  local -a parts=()
  local p

  case "$mode" in
    no | 0 | false | off) ;;
    auto | yes | 1 | true | on | "")
      ip=$(current_ssh_client_ip)
      ;;
    *)
      ip=$(current_ssh_client_ip)
      ;;
  esac

  if [ -n "$extra_ignores" ]; then
    read -r -a parts <<<"${extra_ignores//,/ }"
    for p in "${parts[@]}"; do
      p=$(trim "$p")
      [ -n "$p" ] || continue
      if [[ ! "$p" =~ ^[A-Za-z0-9:./_-]+$ ]]; then
        log_warn "Ignoring invalid fail2ban ignoreip entry: ${p}"
        continue
      fi
      case " $result " in
        *" $p "*) ;;
        *) result+=" $p" ;;
      esac
    done
  fi
  if [ -n "$ip" ]; then
    case " $result " in
      *" $ip "*) ;;
      *) result+=" $ip" ;;
    esac
  fi
  printf '%s' "$result"
}

fail2ban_validate_settings() {
  local ok=0
  if [[ ! "${TEMPER_FAIL2BAN_BANTIME:-}" =~ ^[A-Za-z0-9.+-]+$ ]]; then
    log_error "Invalid TEMPER_FAIL2BAN_BANTIME '${TEMPER_FAIL2BAN_BANTIME}'"
    ok=1
  fi
  if [[ ! "${TEMPER_FAIL2BAN_FINDTIME:-}" =~ ^[A-Za-z0-9.+-]+$ ]]; then
    log_error "Invalid TEMPER_FAIL2BAN_FINDTIME '${TEMPER_FAIL2BAN_FINDTIME}'"
    ok=1
  fi
  if [[ ! "${TEMPER_FAIL2BAN_MAXRETRY:-}" =~ ^[0-9]+$ ]]; then
    log_error "Invalid TEMPER_FAIL2BAN_MAXRETRY '${TEMPER_FAIL2BAN_MAXRETRY}'"
    ok=1
  fi
  if [[ ! "${TEMPER_FAIL2BAN_BACKEND:-}" =~ ^[A-Za-z0-9_-]+$ ]]; then
    log_error "Invalid TEMPER_FAIL2BAN_BACKEND '${TEMPER_FAIL2BAN_BACKEND}'"
    ok=1
  fi
  return "$ok"
}

fail2ban_configure() {
  if ! is_true "$TEMPER_FAIL2BAN"; then
    log_info "fail2ban configuration disabled (TEMPER_FAIL2BAN=0)"
    return 0
  fi
  fail2ban_validate_settings || return 1

  local banaction=""
  banaction=$(fail2ban_effective_banaction) || {
    log_error "Invalid TEMPER_FAIL2BAN_BANACTION '${TEMPER_FAIL2BAN_BANACTION}'"
    return 1
  }
  local banaction_allports="nftables-allports"
  if [[ "$banaction" == iptables* ]]; then
    banaction_allports="iptables-allports"
  fi

  if is_dry_run; then
    log_info "[dry-run] would install fail2ban (+nftables), write /etc/fail2ban/jail.d/99-temper.local (backend=${TEMPER_FAIL2BAN_BACKEND}, banaction=${banaction}, port=${SSH_PORT_EFFECTIVE}, ignoreip=$(fail2ban_build_ignoreip)), validate with fail2ban-client -t and enable fail2ban"
    return 0
  fi

  if ! fail2ban_install; then
    log_warn "Could not install fail2ban (on RHEL/Rocky/Alma, EPEL is required)"
    return 1
  fi
  fail2ban_ensure_nftables || true

  banaction=$(fail2ban_effective_banaction) || banaction="iptables-multiport"
  banaction_allports="nftables-allports"
  if [[ "$banaction" == iptables* ]]; then
    banaction_allports="iptables-allports"
  fi

  local ignoreip=""
  ignoreip=$(fail2ban_build_ignoreip)
  local jail="/etc/fail2ban/jail.d/99-temper.local"

  local jail_changed=0
  write_config_file "$jail" 0644 <<EOF
# Managed by temper - fail2ban SSH protection
[DEFAULT]
backend = ${TEMPER_FAIL2BAN_BACKEND}
banaction = ${banaction}
banaction_allports = ${banaction_allports}
bantime = ${TEMPER_FAIL2BAN_BANTIME}
bantime.increment = true
bantime.factor = 1
findtime = ${TEMPER_FAIL2BAN_FINDTIME}
maxretry = ${TEMPER_FAIL2BAN_MAXRETRY}
ignoreip = ${ignoreip}

[sshd]
enabled = true
port = ${SSH_PORT_EFFECTIVE}
backend = ${TEMPER_FAIL2BAN_BACKEND}
EOF
  jail_changed="$WRITE_CHANGED"

  if ! fail2ban-client -t >>"$LOG_FILE" 2>&1; then
    log_error "fail2ban configuration test failed - rolling back ${jail}"
    restore_from_backup "$jail"
    return 1
  fi
  log_ok "fail2ban configuration test passed (banaction=${banaction}, port=${SSH_PORT_EFFECTIVE})"

  if is_systemd; then
    if service_active fail2ban; then
      if [ "$jail_changed" -eq 1 ]; then
        run_cmd "Restart fail2ban" systemctl restart fail2ban || return 1
      else
        log_debug "fail2ban jail unchanged; not restarting fail2ban"
      fi
    else
      run_cmd "Enable and start fail2ban" systemctl enable --now fail2ban || return 1
    fi
  else
    log_warn "systemd is not running; fail2ban configured but not started"
  fi
  log_ok "fail2ban configured: jail sshd on port ${SSH_PORT_EFFECTIVE}, ignoreip='${ignoreip}'"
  return 0
}

# --- Unattended security updates -------------------------------------------
unattended_upgrades_configure() {
  if ! is_true "$TEMPER_UNATTENDED_UPGRADES"; then
    log_info "Automatic security updates disabled (TEMPER_UNATTENDED_UPGRADES=0)"
    return 0
  fi
  local auto_reboot="false"
  if is_true "$TEMPER_UNATTENDED_AUTO_REBOOT"; then
    auto_reboot="true"
  fi
  if [[ ! "${TEMPER_UNATTENDED_REBOOT_TIME:-}" =~ ^[0-2][0-9]:[0-5][0-9]$ ]]; then
    log_error "Invalid TEMPER_UNATTENDED_REBOOT_TIME '${TEMPER_UNATTENDED_REBOOT_TIME}' (expected HH:MM)"
    return 1
  fi

  if [ "$OS_FAMILY" = "debian" ]; then
    if is_dry_run; then
      log_info "[dry-run] would install unattended-upgrades, configure security-only origins (automatic reboot: ${auto_reboot} at ${TEMPER_UNATTENDED_REBOOT_TIME}) and enable apt daily timers"
      return 0
    fi
    if ! pkg_is_installed unattended-upgrades; then
      pm_refresh_once || return 1
      if ! pm_install unattended-upgrades; then
        log_error "Could not install unattended-upgrades"
        return 1
      fi
    fi
    write_config_file "/etc/apt/apt.conf.d/20auto-upgrades" 0644 <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
APT::Periodic::AutocleanInterval "7";
EOF
    write_config_file "/etc/apt/apt.conf.d/52-temper-unattended-upgrades" 0644 <<EOF
// Managed by temper - security-only unattended upgrades
Unattended-Upgrade::Origins-Pattern {
    "origin=Debian,codename=\${distro_codename},label=Debian-Security";
    "origin=Debian,codename=\${distro_codename}-security,label=Debian-Security";
    "origin=Ubuntu,archive=\${distro_codename}-security";
    "origin=Ubuntu,archive=\${distro_codename}-security,label=Ubuntu";
    "origin=UbuntuESM,suite=\${distro_codename}-infra-security";
    "origin=UbuntuESM,suite=\${distro_codename}-apps-security";
};
Unattended-Upgrade::Automatic-Reboot "${auto_reboot}";
Unattended-Upgrade::Automatic-Reboot-Time "${TEMPER_UNATTENDED_REBOOT_TIME}";
Unattended-Upgrade::Remove-Unused-Kernel-Packages "true";
Unattended-Upgrade::Remove-Unused-Dependencies "true";
EOF
    if is_systemd; then
      local u
      for u in apt-daily.timer apt-daily-upgrade.timer; do
        if systemctl list-unit-files --no-legend "$u" 2>/dev/null | grep -q "^${u//./\\.}"; then
          run_cmd "Enable and start ${u}" systemctl enable --now "$u" || true
        fi
      done
    fi
    log_ok "Unattended security upgrades configured (auto-reboot: ${auto_reboot})"
  else
    if is_dry_run; then
      local dry_reboot="never"
      if [ "$auto_reboot" = "true" ]; then
        dry_reboot="when-needed"
      fi
      log_info "[dry-run] would install dnf-automatic, write /etc/dnf/automatic.conf (upgrade_type=security, apply_updates=yes, reboot=${dry_reboot}) and enable dnf-automatic.timer"
      return 0
    fi
    if ! pkg_is_installed dnf-automatic; then
      pm_refresh_once || return 1
      if ! pm_install dnf-automatic; then
        log_error "Could not install dnf-automatic"
        return 1
      fi
    fi
    local reboot_policy="never"
    if [ "$auto_reboot" = "true" ]; then
      reboot_policy="when-needed"
    fi
    write_config_file "/etc/dnf/automatic.conf" 0644 <<EOF
# Managed by temper - security-only automatic updates
[commands]
upgrade_type = security
download_updates = yes
apply_updates = yes
reboot = ${reboot_policy}
EOF
    if is_systemd && systemctl list-unit-files --no-legend dnf-automatic.timer 2>/dev/null | grep -q '^dnf-automatic\.timer'; then
      run_cmd "Enable and start dnf-automatic.timer" systemctl enable --now dnf-automatic.timer || true
    fi
    log_ok "dnf-automatic security updates configured (reboot: ${reboot_policy})"
  fi
  return 0
}

# --- TUI configuration ------------------------------------------------------
security_configure_firewall() {
  local val="" probe_ports=""
  if ! tui_ask_bool TEMPER_FIREWALL "Firewall" \
    "Configure and enable the host firewall?

- Debian/Ubuntu: ufw
- RHEL / Rocky / Alma / Fedora: firewalld

Default policy: deny incoming, allow outgoing. The SSH port (${TEMPER_SSH_PORT:-22}/tcp) is always allowed first." \
    "$(tui_def_bool "$TEMPER_FIREWALL")"; then
    return 1
  fi
  if ! is_true "$TEMPER_FIREWALL"; then
    return 0
  fi
  if ! val=$(tui_inputbox "Firewall ports" "Extra ports to allow (comma or space separated), e.g. 80/tcp,443/tcp,443/udp.
The SSH port is allowed automatically. Leave empty for SSH only." "$TEMPER_FIREWALL_PORTS"); then
    return 1
  fi
  probe_ports="$TEMPER_FIREWALL_PORTS"
  TEMPER_FIREWALL_PORTS="$val"
  if ! firewall_parse_ports >/dev/null 2>&1; then
    tui_msgbox "Invalid firewall ports" "Use entries like 80/tcp, 443/tcp, 443/udp, 8080 or 9000:9010/tcp."
    TEMPER_FIREWALL_PORTS="$probe_ports"
    return 1
  fi
  if ! tui_ask_bool TEMPER_FIREWALL_DOCKER_PROTECT "Docker firewall safety" \
    "Docker publishes container ports through iptables DNAT/FORWARD rules, which bypass
UFW and firewalld INPUT rules.

Enable DOCKER-USER protection? It drops unsolicited inbound traffic to published
container ports while keeping outbound and inter-container traffic working.
Only takes effect when the Docker CE runtime is selected." \
    "$(tui_def_bool "$TEMPER_FIREWALL_DOCKER_PROTECT")"; then
    return 1
  fi
  return 0
}

security_configure_fail2ban() {
  local val="" rc=0 client_ip=""
  if ! tui_ask_bool TEMPER_FAIL2BAN "fail2ban" \
    "Install and configure fail2ban for SSH brute-force protection?

Uses backend=systemd and nftables (falls back to iptables when nftables is absent),
targets SSH port ${TEMPER_SSH_PORT:-22}, and enables incremental banning." \
    "$(tui_def_bool "$TEMPER_FAIL2BAN")"; then
    return 1
  fi
  if ! is_true "$TEMPER_FAIL2BAN"; then
    return 0
  fi
  client_ip=$(current_ssh_client_ip)
  if [ -n "$client_ip" ]; then
    tui_yesno "fail2ban trusted IP" "Your current SSH client IP is ${client_ip}.

Add it to fail2ban ignoreip so a mistake cannot ban this session?
(127.0.0.1/8 and ::1 are always ignored.)" "yes" || rc=$?
    if [ "$rc" -eq 2 ]; then
      return 1
    fi
    if [ "$rc" -eq 0 ]; then
      case " ${TEMPER_FAIL2BAN_IGNOREIP:-} " in
        *" ${client_ip} "*) ;;
        *) TEMPER_FAIL2BAN_IGNOREIP="${TEMPER_FAIL2BAN_IGNOREIP:+${TEMPER_FAIL2BAN_IGNOREIP} }${client_ip}" ;;
      esac
      TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT="auto"
    else
      TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT="no"
    fi
  fi
  while true; do
    if ! val=$(tui_inputbox "fail2ban bantime" "Ban duration for repeat offenders (e.g. 1h, 10m, 1d):" "$TEMPER_FAIL2BAN_BANTIME"); then
      return 1
    fi
    if [[ "$val" =~ ^[A-Za-z0-9.+-]+$ ]]; then
      TEMPER_FAIL2BAN_BANTIME="$val"
      break
    fi
    tui_msgbox "Invalid bantime" "Use a fail2ban time value such as 1h, 10m or 1d."
  done
  while true; do
    if ! val=$(tui_inputbox "fail2ban maxretry" "Failed attempts allowed within findtime (${TEMPER_FAIL2BAN_FINDTIME}) before banning:" "$TEMPER_FAIL2BAN_MAXRETRY"); then
      return 1
    fi
    if [[ "$val" =~ ^[0-9]+$ ]] && [ "$val" -ge 1 ]; then
      TEMPER_FAIL2BAN_MAXRETRY="$val"
      break
    fi
    tui_msgbox "Invalid maxretry" "Enter a positive integer."
  done
  return 0
}

security_configure_updates() {
  if ! tui_ask_bool TEMPER_UNATTENDED_UPGRADES "Automatic security updates" \
    "Install and enable automatic security-only updates?

- Debian/Ubuntu: unattended-upgrades
- RHEL/Rocky/Alma/Fedora: dnf-automatic (upgrade_type=security)" \
    "$(tui_def_bool "$TEMPER_UNATTENDED_UPGRADES")"; then
    return 1
  fi
  if is_true "$TEMPER_UNATTENDED_UPGRADES"; then
    if ! tui_ask_bool TEMPER_UNATTENDED_AUTO_REBOOT "Automatic reboot" \
      "Allow automatic reboot when security updates require it?

'No' is strongly recommended: reboot manually during a maintenance window." \
      "$(tui_def_bool "$TEMPER_UNATTENDED_AUTO_REBOOT")"; then
      return 1
    fi
  fi
  return 0
}

module_security_configure() {
  local choice=""
  while true; do
    if ! choice=$(tui_hub "Security settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." \
      "firewall" "Firewall .............. [$(tui_state "$TEMPER_FIREWALL") | ports: ${TEMPER_FIREWALL_PORTS:-ssh only} | docker guard: $(tui_state "$TEMPER_FIREWALL_DOCKER_PROTECT")]" \
      "fail2ban" "fail2ban .............. [$(tui_state "$TEMPER_FAIL2BAN") | bantime ${TEMPER_FAIL2BAN_BANTIME} | maxretry ${TEMPER_FAIL2BAN_MAXRETRY}]" \
      "updates" "Auto security updates . [$(tui_state "$TEMPER_UNATTENDED_UPGRADES") | auto-reboot: $(tui_state "$TEMPER_UNATTENDED_AUTO_REBOOT")]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      firewall) security_configure_firewall || return 1 ;;
      fail2ban) security_configure_fail2ban || return 1 ;;
      updates) security_configure_updates || return 1 ;;
    esac
  done
}

module_security_summary() {
  local fw="ufw"
  if [ "$OS_FAMILY" != "debian" ]; then
    fw="firewalld"
  fi
  printf '  Firewall (%s): %s | allow SSH %s/tcp + extra ports: %s\n' \
    "$fw" "$(tui_state "$TEMPER_FIREWALL")" "$SSH_PORT_EFFECTIVE" "${TEMPER_FIREWALL_PORTS:-none}"
  printf '  Docker firewall (DOCKER-USER) protection: %s\n' "$(tui_state "$TEMPER_FIREWALL_DOCKER_PROTECT")"
  printf '  fail2ban: %s | backend=%s banaction=%s port=%s bantime=%s findtime=%s maxretry=%s\n' \
    "$(tui_state "$TEMPER_FAIL2BAN")" "$TEMPER_FAIL2BAN_BACKEND" "$TEMPER_FAIL2BAN_BANACTION" "$SSH_PORT_EFFECTIVE" \
    "$TEMPER_FAIL2BAN_BANTIME" "$TEMPER_FAIL2BAN_FINDTIME" "$TEMPER_FAIL2BAN_MAXRETRY"
  printf '  fail2ban ignoreip extras: %s | trust current SSH client: %s\n' "${TEMPER_FAIL2BAN_IGNOREIP:-none}" "$TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT"
  printf '  automatic security updates: %s (auto-reboot: %s at %s)\n' \
    "$(tui_state "$TEMPER_UNATTENDED_UPGRADES")" "$(tui_state "$TEMPER_UNATTENDED_AUTO_REBOOT")" "$TEMPER_UNATTENDED_REBOOT_TIME"
}

# --- Module entry point -----------------------------------------------------
module_security_run() {
  local rc=0
  if valid_port "${TEMPER_SSH_PORT:-}"; then
    SSH_PORT_EFFECTIVE="$TEMPER_SSH_PORT"
  fi
  firewall_configure || rc=1
  firewall_configure_docker_protection || rc=1
  fail2ban_configure || rc=1
  unattended_upgrades_configure || rc=1
  return "$rc"
}
