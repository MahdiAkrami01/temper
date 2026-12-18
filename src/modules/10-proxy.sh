# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 10-proxy.sh - APT / DNF / shell env / container / proxychains4 proxy setup
# Runs FIRST so every later package download can use the proxy.
# ---------------------------------------------------------------------------

PROXY_SCHEME=""
PROXY_HOST=""
PROXY_PORT=""
PROXY_USER=""
PROXY_PASS=""
PROXY_URL_CLEAN=""
PROXY_URL_NOAUTH=""

_proxy_configured() {
  [ -n "${TEMPER_PROXY_URL:-}" ]
}

# Whether the proxy should run for this invocation. An explicitly supplied
# TEMPER_PROXY_URL (environment or --config) means "enable it", even when a
# saved config file remembered TEMPER_PROXY_ENABLED=0 from --proxy-off.
proxy_enabled_for_run() {
  if is_true "${TEMPER_PROXY_ENABLED:-0}"; then
    return 0
  fi
  if [ "${PROXY_DISABLED_FOR_RUN:-0}" -eq 1 ]; then
    return 1
  fi
  if [ -n "${TEMPER_ENV_EXPLICIT[TEMPER_PROXY_URL]:-}" ] && [ -n "${TEMPER_PROXY_URL:-}" ]; then
    return 0
  fi
  if [ "${CONFIG_SET_PROXY_URL:-0}" -eq 1 ] && [ -n "${TEMPER_PROXY_URL:-}" ]; then
    return 0
  fi
  return 1
}

_proxy_escape_dq() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  printf '%s' "$s"
}

# --- Live proxy state -------------------------------------------------------
proxy_is_active() {
  [ -f /etc/apt/apt.conf.d/99proxy ] && return 0
  [ -f /etc/profile.d/99-temper-proxy.sh ] && return 0
  [ -f /etc/systemd/system/docker.service.d/http-proxy.conf ] && return 0
  [ -f /etc/containers/containers.conf.d/99-temper-proxy.conf ] && return 0
  if [ -f /etc/dnf/dnf.conf ] && grep -qE '^[[:space:]]*proxy[[:space:]]*=' /etc/dnf/dnf.conf 2>/dev/null; then
    return 0
  fi
  if [ -f /etc/proxychains4.conf ] && grep -q 'Managed by temper' /etc/proxychains4.conf 2>/dev/null; then
    return 0
  fi
  if [ -f /etc/proxychains.conf ] && grep -q 'Managed by temper' /etc/proxychains.conf 2>/dev/null; then
    return 0
  fi
  return 1
}

# Short one-line description for the dashboard, backtitle and menus.
proxy_badge_text() {
  local state="OFF"
  if proxy_is_active; then
    state="ON"
  fi
  if [ -n "${TEMPER_PROXY_URL:-}" ]; then
    if parse_proxy_url "$TEMPER_PROXY_URL" 2>/dev/null; then
      printf '%s (%s://%s:%s)' "$state" "$PROXY_SCHEME" "$PROXY_HOST" "$PROXY_PORT"
    else
      printf '%s (saved URL is invalid)' "$state"
    fi
  else
    printf '%s' "$state"
  fi
}

# --- Persistent writers -----------------------------------------------------
proxy_export_session() {
  export http_proxy="$TEMPER_PROXY_URL"
  export https_proxy="$TEMPER_PROXY_URL"
  export all_proxy="$TEMPER_PROXY_URL"
  export no_proxy="$TEMPER_NO_PROXY"
  export HTTP_PROXY="$TEMPER_PROXY_URL"
  export HTTPS_PROXY="$TEMPER_PROXY_URL"
  export ALL_PROXY="$TEMPER_PROXY_URL"
  export NO_PROXY="$TEMPER_NO_PROXY"
}

proxy_write_apt() {
  local path="/etc/apt/apt.conf.d/99proxy"
  local mode="0644"
  local escaped
  escaped=$(_proxy_escape_dq "$TEMPER_PROXY_URL")
  if [ -n "$PROXY_USER" ] && [ -n "$PROXY_PASS" ]; then
    mode="0600"
  fi
  write_config_file "$path" "$mode" <<EOF
// Managed by temper - APT proxy configuration
Acquire::http::Proxy "${escaped}";
Acquire::https::Proxy "${escaped}";
Acquire::socks::Proxy "${escaped}";
EOF
}

# Idempotently set (or clear, when PROXY_URL_CLEAN is empty) proxy keys in the
# [main] section of /etc/dnf/dnf.conf without touching anything else.
proxy_write_dnf_conf() {
  local conf="/etc/dnf/dnf.conf"
  local kv out mode="0644"
  if [ -z "$PROXY_URL_CLEAN" ] && [ ! -f "$conf" ]; then
    return 0
  fi
  kv=$(mktemp "${TEMPER_TMPDIR}/dnfkv.XXXXXX")
  out=$(mktemp "${TEMPER_TMPDIR}/dnfout.XXXXXX")
  if [ -n "$PROXY_URL_NOAUTH" ]; then
    {
      printf 'proxy=%s\n' "$PROXY_URL_NOAUTH"
      if [ -n "$PROXY_USER" ]; then printf 'proxy_username=%s\n' "$PROXY_USER"; fi
      if [ -n "$PROXY_PASS" ]; then printf 'proxy_password=%s\n' "$PROXY_PASS"; fi
    } >>"$kv"
    if [ -n "$PROXY_USER" ] && [ -n "$PROXY_PASS" ]; then
      mode="0600"
    fi
  fi
  if [ -f "$conf" ]; then
    awk -v kvfile="$kv" '
      BEGIN { inmain = 0; seen = 0; done = 0 }
      {
        line = $0
        if (line ~ /^[[:space:]]*\[.*\][[:space:]]*$/) {
          inmain = (line ~ /^[[:space:]]*\[main\][[:space:]]*$/)
          if (inmain) { seen = 1 }
          print line
          if (inmain && !done) {
            while ((getline kv < kvfile) > 0) print kv
            close(kvfile)
            done = 1
          }
          next
        }
        if (inmain && line ~ /^[[:space:]]*proxy(_username|_password)?[[:space:]]*=/) next
        print line
      }
      END {
        if (!seen) {
          print "[main]"
          while ((getline kv < kvfile) > 0) print kv
          close(kvfile)
        }
      }
    ' "$conf" >"$out"
  else
    printf '[main]\n' >"$out"
    cat "$kv" >>"$out"
  fi
  write_config_file "$conf" "$mode" <"$out"
  rm -f "$kv" "$out"
}

proxy_write_env() {
  local path="/etc/profile.d/99-temper-proxy.sh"
  local qurl qnoproxy
  qurl=$(sh_single_quote "$TEMPER_PROXY_URL")
  qnoproxy=$(sh_single_quote "$TEMPER_NO_PROXY")
  write_config_file "$path" 0644 <<EOF
# Managed by temper - shell proxy environment
export http_proxy=${qurl}
export https_proxy=${qurl}
export all_proxy=${qurl}
export no_proxy=${qnoproxy}
export HTTP_PROXY="\$http_proxy"
export HTTPS_PROXY="\$https_proxy"
export ALL_PROXY="\$all_proxy"
export NO_PROXY="\$no_proxy"
EOF
}

proxy_write_docker() {
  local path="/etc/systemd/system/docker.service.d/http-proxy.conf"
  local e_url e_noproxy
  e_url=$(_proxy_escape_dq "$TEMPER_PROXY_URL")
  e_noproxy=$(_proxy_escape_dq "$TEMPER_NO_PROXY")
  write_config_file "$path" 0644 <<EOF
# Managed by temper - Docker daemon proxy
[Service]
Environment="HTTP_PROXY=${e_url}" "HTTPS_PROXY=${e_url}" "ALL_PROXY=${e_url}" "NO_PROXY=${e_noproxy}" "http_proxy=${e_url}" "https_proxy=${e_url}" "all_proxy=${e_url}" "no_proxy=${e_noproxy}"
EOF
  if is_systemd; then
    run_cmd "Reload systemd manager configuration" systemctl daemon-reload
    if service_active docker; then
      run_cmd "Restart docker to apply proxy environment" systemctl restart docker
    fi
  fi
}

proxy_write_podman() {
  local path="/etc/containers/containers.conf.d/99-temper-proxy.conf"
  local e_url e_noproxy
  e_url=$(_proxy_escape_dq "$TEMPER_PROXY_URL")
  e_noproxy=$(_proxy_escape_dq "$TEMPER_NO_PROXY")
  write_config_file "$path" 0644 <<EOF
# Managed by temper - Podman engine proxy environment
[engine]
env = [
  "http_proxy=${e_url}",
  "https_proxy=${e_url}",
  "all_proxy=${e_url}",
  "no_proxy=${e_noproxy}",
  "HTTP_PROXY=${e_url}",
  "HTTPS_PROXY=${e_url}",
  "ALL_PROXY=${e_url}",
  "NO_PROXY=${e_noproxy}",
]
EOF
  if is_systemd && service_active podman.socket; then
    run_cmd "Restart podman.socket to apply proxy environment" systemctl restart podman.socket
  fi
}

proxy_configure_containers() {
  case "${TEMPER_CONTAINER_RUNTIME:-none}" in
    docker) proxy_write_docker ;;
    podman) proxy_write_podman ;;
    *)
      log_info "Container runtime is '${TEMPER_CONTAINER_RUNTIME:-none}'; skipping container proxy configuration"
      ;;
  esac
}

proxychains_conf_path() {
  if [ "$TEMPER_PROXYCHAINS_CONF" != "auto" ]; then
    printf '%s' "$TEMPER_PROXYCHAINS_CONF"
    return 0
  fi
  if [ "$OS_FAMILY" = "debian" ]; then
    printf '/etc/proxychains4.conf'
  elif [ -f /etc/proxychains.conf ] || [ ! -f /etc/proxychains4.conf ]; then
    printf '/etc/proxychains.conf'
  else
    printf '/etc/proxychains4.conf'
  fi
}

proxy_write_proxychains() {
  local pkg="proxychains4"
  if [ "$OS_FAMILY" = "rhel" ]; then
    pkg="proxychains-ng"
  fi
  if ! pkg_is_installed "$pkg"; then
    if ! pm_refresh_once; then
      log_warn "Could not refresh package metadata for ${pkg}; skipping proxychains4 configuration"
      return 0
    fi
    if ! pm_install "$pkg"; then
      log_warn "Could not install ${pkg}; skipping proxychains4 configuration"
      return 0
    fi
  fi
  local chain_type="http"
  case "$PROXY_SCHEME" in
    socks5h | socks5) chain_type="socks5" ;;
    http | https) chain_type="http" ;;
  esac
  local conf proxy_line
  conf=$(proxychains_conf_path)
  proxy_line="${chain_type} ${PROXY_HOST} ${PROXY_PORT}"
  if [ -n "$PROXY_USER" ]; then
    proxy_line+=" ${PROXY_USER} ${PROXY_PASS}"
  fi
  write_config_file "$conf" 0644 <<EOF
# Managed by temper - proxychains4 configuration
strict_chain
quiet_mode
proxy_dns
remote_dns_subnet 224
tcp_read_time_out 15000
tcp_connect_time_out 8000
localnet 127.0.0.0/255.0.0.0
localnet ::1/128
localnet 10.0.0.0/255.0.0.0
localnet 172.16.0.0/255.240.0.0
localnet 192.168.0.0/255.255.0.0

[ProxyList]
${proxy_line}
EOF
}

proxy_remove_all() {
  remove_file "/etc/apt/apt.conf.d/99proxy"
  PROXY_URL_CLEAN=""
  PROXY_URL_NOAUTH=""
  PROXY_USER=""
  PROXY_PASS=""
  proxy_write_dnf_conf
  remove_file "/etc/profile.d/99-temper-proxy.sh"
  remove_file "/etc/systemd/system/docker.service.d/http-proxy.conf"
  remove_file "/etc/containers/containers.conf.d/99-temper-proxy.conf"
  if is_systemd; then
    run_cmd "Reload systemd manager configuration" systemctl daemon-reload
  fi
  local pc
  for pc in /etc/proxychains4.conf /etc/proxychains.conf; do
    if [ -f "$pc" ] && grep -q '^# Managed by temper' "$pc" 2>/dev/null; then
      remove_file "$pc"
    fi
  done
  log_ok "temper-managed proxy configuration removed"
}

# --- TUI switch -------------------------------------------------------------
# Global, not saved: set when the user turns the proxy OFF from the TUI.
PROXY_DISABLED_FOR_RUN=0

# proxy_switch_menu <live|plan>
#   live: on/off are applied to the system immediately (dashboard)
#   plan: on/off only change what the upcoming run will do
proxy_switch_menu() {
  local mode="${1:-live}"
  local status="" choice="" url=""
  local -a items=(
    "on" "Enable / Turn ON (one step when a URL is saved)"
    "off" "Disable / Turn OFF (keeps the URL saved)"
    "edit" "Edit URL and targets"
    "session" "Use for this run only (session)"
  )
  if [ "$mode" = "plan" ]; then
    items=("done" "Continue with these settings" "${items[@]}")
  fi
  status=$(proxy_badge_text)
  if ! choice=$(tui_menu "Proxy switch" "Current status: ${status}
Saved URL: ${TEMPER_PROXY_URL:-none}" "${items[@]}"); then
    return 1
  fi
  case "$choice" in
    done)
      return 0
      ;;
    on)
      if [ -z "${TEMPER_PROXY_URL:-}" ]; then
        if ! url=$(tui_inputbox "Proxy URL" "Proxy URL (http://, https://, socks5://, socks5h://):" ""); then
          return 1
        fi
        TEMPER_PROXY_URL="$url"
      fi
      if ! valid_proxy_url "$TEMPER_PROXY_URL"; then
        tui_msgbox "Invalid proxy URL" "The URL '${TEMPER_PROXY_URL}' is not valid."
        return 1
      fi
      TEMPER_PROXY_ENABLED=1
      PROXY_DISABLED_FOR_RUN=0
      if [ "$mode" = "live" ]; then
        if [ "${TEMPER_PROXY_SCOPE,,}" = "session" ]; then
          proxy_export_session
          log_ok "Proxy exported for this run only"
        elif ! module_proxy_run; then
          tui_msgbox "Proxy error" "Could not apply the proxy configuration. See ${LOG_FILE} for details."
        fi
      fi
      ;;
    off)
      TEMPER_PROXY_ENABLED=0
      PROXY_DISABLED_FOR_RUN=1
      if [ "$mode" = "live" ]; then
        if proxy_remove_all; then
          log_ok "Proxy is OFF (URL kept for later)"
        else
          tui_msgbox "Proxy error" "Could not remove the proxy configuration. See ${LOG_FILE} for details."
        fi
      fi
      ;;
    edit)
      proxy_edit_settings || return 1
      ;;
    session)
      if [ -z "${TEMPER_PROXY_URL:-}" ]; then
        if ! url=$(tui_inputbox "Proxy URL" "Proxy URL for this run only:" ""); then
          return 1
        fi
        TEMPER_PROXY_URL="$url"
      fi
      if ! valid_proxy_url "$TEMPER_PROXY_URL"; then
        tui_msgbox "Invalid proxy URL" "The URL '${TEMPER_PROXY_URL}' is not valid."
        return 1
      fi
      TEMPER_PROXY_SCOPE="session"
      TEMPER_PROXY_ENABLED=1
      PROXY_DISABLED_FOR_RUN=0
      proxy_export_session
      ;;
  esac
  tui_refresh_backtitle
  if [ "$mode" = "live" ] && ! is_dry_run; then
    state_save || true
  fi
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_proxy_configure() {
  local choice=""
  while true; do
    if ! choice=$(tui_menu "Proxy" "Status: $(proxy_badge_text)
Saved URL: ${TEMPER_PROXY_URL:-none}" \
      "done" "Continue with these settings" \
      "switch" "Turn ON / OFF or use session only (one step)" \
      "edit" "Edit URL, scope and targets"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      switch) proxy_switch_menu plan || return 1 ;;
      edit) proxy_edit_settings || return 1 ;;
    esac
  done
}

proxy_edit_settings() {
  local url="" scope="" selected="" tag
  if ! url=$(tui_inputbox "Proxy configuration" "Proxy URL (http://, https://, socks5://, socks5h://, optional user:pass@host:port).
Leave empty to skip proxy setup." "$TEMPER_PROXY_URL"); then
    return 1
  fi
  if [ -z "$url" ]; then
    TEMPER_PROXY_URL=""
    log_info "Proxy setup skipped (empty URL)"
    return 0
  fi
  while ! valid_proxy_url "$url"; do
    tui_msgbox "Invalid proxy URL" "The URL '${url}' is not valid.

Expected forms:
  http://host:port
  https://user:pass@host:port
  socks5h://host:port"
    if ! url=$(tui_inputbox "Proxy configuration" "Proxy URL (leave empty to skip):" "$TEMPER_PROXY_URL"); then
      return 1
    fi
    if [ -z "$url" ]; then
      TEMPER_PROXY_URL=""
      return 0
    fi
  done
  TEMPER_PROXY_URL="$url"

  if ! scope=$(tui_menu "Proxy scope" "How should the proxy be applied?" \
    "persistent" "Persist proxy configuration to disk (recommended)" \
    "session" "Use proxy for this temper run only (nothing persisted)"); then
    return 1
  fi
  TEMPER_PROXY_SCOPE="$scope"

  if [ "$scope" = "persistent" ]; then
    if ! selected=$(tui_checklist "Proxy targets" "Select every target that should persist the proxy:" \
      "apt" "APT: /etc/apt/apt.conf.d/99proxy (Debian)" "$(tui_state "$TEMPER_PROXY_APT")" \
      "dnf" "DNF: proxy= in /etc/dnf/dnf.conf (RedHat)" "$(tui_state "$TEMPER_PROXY_DNF")" \
      "env" "Shell env: /etc/profile.d/99-temper-proxy.sh" "$(tui_state "$TEMPER_PROXY_ENV")" \
      "containers" "Containers: Docker drop-in / Podman env" "$(tui_state "$TEMPER_PROXY_CONTAINERS")" \
      "proxychains" "proxychains4: install and configure" "$(tui_state "$TEMPER_PROXY_PROXYCHAINS")"); then
      return 1
    fi
    TEMPER_PROXY_APT=0
    TEMPER_PROXY_DNF=0
    TEMPER_PROXY_ENV=0
    TEMPER_PROXY_CONTAINERS=0
    TEMPER_PROXY_PROXYCHAINS=0
    while IFS= read -r tag; do
      [ -n "$tag" ] || continue
      case "$tag" in
        apt) TEMPER_PROXY_APT=1 ;;
        dnf) TEMPER_PROXY_DNF=1 ;;
        env) TEMPER_PROXY_ENV=1 ;;
        containers) TEMPER_PROXY_CONTAINERS=1 ;;
        proxychains) TEMPER_PROXY_PROXYCHAINS=1 ;;
      esac
    done <<<"$selected"
  fi
  return 0
}

module_proxy_summary() {
  if is_true "$TEMPER_PROXY_REMOVE"; then
    printf '  Remove all temper-managed proxy configuration\n'
    return 0
  fi
  if ! _proxy_configured; then
    printf '  No proxy URL set - module will be skipped\n'
    return 0
  fi
  if [ "${PROXY_DISABLED_FOR_RUN:-0}" -eq 1 ] || ! proxy_enabled_for_run; then
    printf '  Proxy is OFF (URL kept saved)\n'
    return 0
  fi
  if ! valid_proxy_url "$TEMPER_PROXY_URL" || ! parse_proxy_url "$TEMPER_PROXY_URL"; then
    printf '  INVALID proxy URL: %s\n' "$TEMPER_PROXY_URL"
    return 0
  fi
  printf '  Proxy: %s://%s:%s (credentials hidden)\n' "$PROXY_SCHEME" "$PROXY_HOST" "$PROXY_PORT"
  printf '  Scope: %s\n' "$TEMPER_PROXY_SCOPE"
  if [ "${TEMPER_PROXY_SCOPE,,}" = "persistent" ]; then
    printf '  Targets: apt=%s dnf=%s env=%s containers=%s proxychains=%s\n' \
      "$(tui_state "$TEMPER_PROXY_APT")" "$(tui_state "$TEMPER_PROXY_DNF")" "$(tui_state "$TEMPER_PROXY_ENV")" \
      "$(tui_state "$TEMPER_PROXY_CONTAINERS")" "$(tui_state "$TEMPER_PROXY_PROXYCHAINS")"
    printf '  no_proxy: %s\n' "$TEMPER_NO_PROXY"
  fi
}

# --- Module entry point -----------------------------------------------------
module_proxy_run() {
  if [ "${PROXY_DISABLED_FOR_RUN:-0}" -eq 1 ]; then
    log_info "Proxy was turned off in the switch - skipping the proxy module"
    return 0
  fi
  if is_true "$TEMPER_PROXY_REMOVE"; then
    log_info "Removing temper-managed proxy configuration"
    proxy_remove_all
    return 0
  fi
  if ! _proxy_configured; then
    log_info "No proxy configured (TEMPER_PROXY_URL is empty) - skipping proxy module"
    return 0
  fi
  if ! proxy_enabled_for_run; then
    log_info "Proxy is currently OFF (TEMPER_PROXY_ENABLED=0); skipping"
    return 0
  fi
  if ! valid_proxy_url "$TEMPER_PROXY_URL"; then
    log_error "Invalid TEMPER_PROXY_URL (expected http://, https://, socks5:// or socks5h:// with optional credentials)"
    return 1
  fi
  if ! parse_proxy_url "$TEMPER_PROXY_URL"; then
    log_error "Could not parse TEMPER_PROXY_URL"
    return 1
  fi
  if ! valid_port "$PROXY_PORT"; then
    log_error "Invalid proxy port: ${PROXY_PORT}"
    return 1
  fi

  # Always export for the remainder of this run so later downloads use it.
  proxy_export_session

  local scope="${TEMPER_PROXY_SCOPE,,}"
  if [ "$scope" = "session" ] || [ "$scope" = "run" ] || [ "$scope" = "temp" ] || [ "$scope" = "temporary" ]; then
    log_ok "Proxy exported for this temper run only (scope=${TEMPER_PROXY_SCOPE})"
    return 0
  fi
  if [ "$scope" != "persistent" ]; then
    log_error "Invalid TEMPER_PROXY_SCOPE '${TEMPER_PROXY_SCOPE}' (expected persistent or session)"
    return 1
  fi

  log_info "Configuring persistent proxy for ${PROXY_SCHEME}://${PROXY_HOST}:${PROXY_PORT}"
  if is_true "$TEMPER_PROXY_APT"; then
    if [ "$OS_FAMILY" = "debian" ]; then
      proxy_write_apt
    else
      log_debug "Skipping APT proxy on non-Debian family"
    fi
  fi
  if is_true "$TEMPER_PROXY_DNF"; then
    if [ "$OS_FAMILY" = "rhel" ]; then
      proxy_write_dnf_conf
    else
      log_debug "Skipping DNF proxy on non-RedHat family"
    fi
  fi
  if is_true "$TEMPER_PROXY_ENV"; then
    proxy_write_env
  fi
  if is_true "$TEMPER_PROXY_CONTAINERS"; then
    proxy_configure_containers
  fi
  if is_true "$TEMPER_PROXY_PROXYCHAINS"; then
    proxy_write_proxychains
  fi
  export TEMPER_PROXY_ENABLED=1
  log_ok "Proxy configuration complete"
  return 0
}
