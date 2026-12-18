# shellcheck shell=bash
# shellcheck disable=SC2034  # shared state consumed by bundled fragments
# ---------------------------------------------------------------------------
# 02-core.sh - logging, colors, detection, backups, idempotent file helpers
# ---------------------------------------------------------------------------

# --- Global state -----------------------------------------------------------
OS_ID=""
OS_LIKE=""
OS_VERSION_ID=""
OS_VERSION_CODENAME=""
OS_NAME=""
OS_PRETTY_NAME=""
OS_FAMILY=""
ARCH=""
ARCH_RAW=""
PKG_MGR=""
VIRT_TYPE="none"
IS_KVM=0
IS_CONTAINER=0
IS_VM=0

IS_DRY_RUN=0
IS_UNATTENDED=0

LOG_FILE=""
BACKUP_ROOT=""
RUN_TS=""
BACKUP_INITIALIZED=0
TEMPER_TMPDIR=""
WRITE_CHANGED=0
REBOOT_REQUIRED=0
PM_REFRESHED=0

SSH_PORT_EFFECTIVE="${TEMPER_SSH_PORT:-22}"
ADMIN_USER_EFFECTIVE=""
INSTALLED_KEY_TARGET=""
INSTALLED_KEY_COUNT=0

declare -A BACKED_UP=()
declare -A CREATED_BY_TEMPER=()
declare -A SELECTED=()
declare -a SELECTED_LIST=()
declare -a FAILED_MODULES=()

MODULE_ORDER=(proxy system packages memory tuned systemd ssh security containers)
declare -A MODULE_LABELS=(
  [proxy]="Proxy config (APT, DNF, shell env, containers, proxychains4)"
  [system]="Updates, timezone, NTP, hostname, locale, QEMU agent"
  [packages]="Essential tools, lsd global config, shell aliases"
  [memory]="ZRAM (zstd) + optional emergency swapfile"
  [tuned]="tuned profile, TCP BBR/FQ, network & sysctl tuning"
  [systemd]="journald, systemd manager drop-ins, security limits"
  [ssh]="Admin user, sudo, SSH keys, SSH hardening"
  [security]="Firewall, fail2ban, unattended security updates"
  [containers]="Container runtime: Docker CE or Podman + official Compose"
)

# --- Colors -----------------------------------------------------------------
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  C_RESET=$'\033[0m'
  C_BOLD=$'\033[1m'
  C_DIM=$'\033[2m'
  C_RED=$'\033[31m'
  C_GREEN=$'\033[32m'
  C_YELLOW=$'\033[33m'
  C_CYAN=$'\033[36m'
else
  C_RESET=""
  C_BOLD=""
  C_DIM=""
  C_RED=""
  C_GREEN=""
  C_YELLOW=""
  C_CYAN=""
fi

# --- Output style (Unicode when the locale supports it) ---------------------
UNICODE_OK=0
SEP_BULLET="|"
SEP_PIPE="|"
ICON_STEP=">"
LOG_TAG_OK="OK"
LOG_TAG_WARN="WARN"
LOG_TAG_ERROR="ERROR"
BOX_TL="+"
BOX_TR="+"
BOX_BL="+"
BOX_BR="+"
BOX_H="-"
BOX_V="|"

init_output_style() {
  local charmap=""
  charmap=$(locale charmap 2>/dev/null || true)
  UNICODE_OK=0
  case "$charmap" in
    UTF-8 | utf8 | UTF8) UNICODE_OK=1 ;;
  esac
  if [ -z "$charmap" ]; then
    case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
      *[Uu][Tt][Ff]-8* | *[Uu][Tt][Ff]8*) UNICODE_OK=1 ;;
    esac
  fi
  if [ "$UNICODE_OK" -eq 1 ]; then
    SEP_BULLET="•"
    SEP_PIPE="│"
    ICON_STEP="▸"
    LOG_TAG_OK="✔"
    LOG_TAG_WARN="⚠"
    LOG_TAG_ERROR="✖"
    BOX_TL="╭"
    BOX_TR="╮"
    BOX_BL="╰"
    BOX_BR="╯"
    BOX_H="─"
    BOX_V="│"
  else
    SEP_BULLET="|"
    SEP_PIPE="|"
    ICON_STEP=">"
    LOG_TAG_OK="OK"
    LOG_TAG_WARN="WARN"
    LOG_TAG_ERROR="ERROR"
    BOX_TL="+"
    BOX_TR="+"
    BOX_BL="+"
    BOX_BR="+"
    BOX_H="-"
    BOX_V="|"
  fi
  return 0
}

# --- Logging ----------------------------------------------------------------
_log_plain() {
  [ -n "$LOG_FILE" ] || return 0
  printf '%s\n' "$1" >>"$LOG_FILE" 2>/dev/null || true
}

log_info() {
  local line
  line=$(printf '[%s] %-5s %s' "$(date '+%H:%M:%S')" "INFO" "$*")
  printf '%s%s%s\n' "$C_CYAN" "$line" "$C_RESET"
  _log_plain "$line"
}

log_ok() {
  local line
  line=$(printf '[%s] %-5s %s' "$(date '+%H:%M:%S')" "$LOG_TAG_OK" "$*")
  printf '%s%s%s\n' "$C_GREEN" "$line" "$C_RESET"
  _log_plain "$line"
}

log_warn() {
  local line
  line=$(printf '[%s] %-5s %s' "$(date '+%H:%M:%S')" "$LOG_TAG_WARN" "$*")
  printf '%s%s%s\n' "$C_YELLOW" "$line" "$C_RESET" >&2
  _log_plain "$line"
}

log_error() {
  local line
  line=$(printf '[%s] %-5s %s' "$(date '+%H:%M:%S')" "$LOG_TAG_ERROR" "$*")
  printf '%s%s%s\n' "$C_RED" "$line" "$C_RESET" >&2
  _log_plain "$line"
}

# Crisp box header. Uses Unicode box drawing when the locale supports it.
log_section() {
  local title="$*"
  local width=78
  local fill top bottom
  if [ "$UNICODE_OK" -eq 1 ]; then
    fill=$((width - 5 - ${#title}))
    [ "$fill" -lt 4 ] && fill=4
    printf -v top '%*s' "$fill" ''
    top="${top// /$BOX_H}"
    printf -v bottom '%*s' "$((width - 2))" ''
    bottom="${bottom// /$BOX_H}"
    printf '\n%s%s%s %s %s%s%s\n%s%s%s%s\n' \
      "$C_BOLD$C_CYAN" "$BOX_TL" "$BOX_H" "$title" "$top" "$BOX_TR" "$C_RESET" \
      "$C_BOLD$C_CYAN" "$BOX_BL" "$bottom" "$BOX_BR$C_RESET"
  else
    fill=$((width - 5 - ${#title}))
    [ "$fill" -lt 4 ] && fill=4
    printf -v top '%*s' "$fill" ''
    top="${top// /-}"
    printf -v bottom '%*s' "$((width - 2))" ''
    bottom="${bottom// /-}"
    printf '\n%s%s%s %s %s%s%s\n%s%s%s%s\n' \
      "$C_BOLD$C_CYAN" "$BOX_TL" "$BOX_H" "$title" "$top" "$BOX_TR" "$C_RESET" \
      "$C_BOLD$C_CYAN" "$BOX_BL" "$bottom" "$BOX_BR$C_RESET"
  fi
  _log_plain ""
  _log_plain "$BOX_TL$BOX_H $title "
  _log_plain "$BOX_BL"
}

log_debug() {
  if is_true "${TEMPER_VERBOSE:-0}"; then
    local line
    line="[$(date '+%H:%M:%S')] DEBUG $*"
    printf '%s%s%s\n' "$C_DIM" "$line" "$C_RESET" >&2
    _log_plain "$line"
  fi
}

die() {
  log_error "$*"
  exit 1
}

# --- Small utilities --------------------------------------------------------
have() {
  command -v "$1" >/dev/null 2>&1
}

is_true() {
  case "${1:-}" in
    1 | true | TRUE | True | yes | YES | Yes | on | ON | On) return 0 ;;
    *) return 1 ;;
  esac
}

is_dry_run() {
  [ "$IS_DRY_RUN" -eq 1 ]
}

is_systemd() {
  [ -d /run/systemd/system ] && have systemctl
}

trim() {
  local s="${1:-}"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

init_runtime() {
  RUN_TS=$(date '+%Y%m%d-%H%M%S')
  TEMPER_TMPDIR=$(mktemp -d "${TMPDIR:-/tmp}/temper.XXXXXX")
  trap 'rm -rf "${TEMPER_TMPDIR:-}" 2>/dev/null || true' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
}

init_logging() {
  local target="${TEMPER_LOG_FILE:-}"
  if [ -z "$target" ]; then
    if is_dry_run; then
      target="${TEMPER_TMPDIR}/temper-dry-run.log"
    else
      target="/var/log/temper.log"
    fi
  fi
  if (mkdir -p "$(dirname "$target")" 2>/dev/null && : >>"$target" 2>/dev/null); then
    LOG_FILE="$target"
    chmod 0640 "$LOG_FILE" 2>/dev/null || true
    return 0
  fi
  LOG_FILE="${TEMPER_TMPDIR}/temper.log"
  : >>"$LOG_FILE"
  log_warn "Cannot write to ${target}; logging to ${LOG_FILE}"
}

# --- Detection --------------------------------------------------------------
detect_os() {
  local k v
  OS_ID=""
  OS_LIKE=""
  OS_VERSION_ID=""
  OS_VERSION_CODENAME=""
  OS_NAME=""
  OS_PRETTY_NAME=""
  if [ -r /etc/os-release ]; then
    while IFS='=' read -r k v; do
      [ -n "${k:-}" ] || continue
      case "$v" in
        \"*\") v="${v#\"}" ; v="${v%\"}" ;;
      esac
      case "$k" in
        ID) OS_ID="$v" ;;
        ID_LIKE) OS_LIKE="$v" ;;
        VERSION_ID) OS_VERSION_ID="$v" ;;
        VERSION_CODENAME) OS_VERSION_CODENAME="$v" ;;
        UBUNTU_CODENAME) [ -n "$OS_VERSION_CODENAME" ] || OS_VERSION_CODENAME="$v" ;;
        NAME) OS_NAME="$v" ;;
        PRETTY_NAME) OS_PRETTY_NAME="$v" ;;
      esac
    done </etc/os-release
  fi
  OS_ID="${OS_ID,,}"
  OS_LIKE="${OS_LIKE,,}"
  case "$OS_ID" in
    debian | ubuntu | linuxmint | pop | raspbian | kali | devuan) OS_FAMILY="debian" ;;
    rhel | centos | rocky | almalinux | ol | oracle | fedora | amzn) OS_FAMILY="rhel" ;;
    *)
      if [[ " $OS_LIKE " == *" debian "* ]] || [[ " $OS_LIKE " == *" ubuntu "* ]]; then
        OS_FAMILY="debian"
      elif [[ " $OS_LIKE " == *" rhel "* ]] || [[ " $OS_LIKE " == *" fedora "* ]] || [[ " $OS_LIKE " == *" centos "* ]]; then
        OS_FAMILY="rhel"
      else
        OS_FAMILY="unknown"
      fi
      ;;
  esac
    case "$OS_FAMILY" in
    debian) PKG_MGR="apt" ;;
    rhel) PKG_MGR="dnf" ;;
    *)
      if have apt-get; then
        PKG_MGR="apt"
      elif have dnf; then
        PKG_MGR="dnf"
      else
        PKG_MGR=""
      fi
      ;;
  esac
  return 0
}

detect_arch() {
  ARCH_RAW=$(uname -m)
  case "$ARCH_RAW" in
    x86_64 | amd64) ARCH="amd64" ;;
    aarch64 | arm64) ARCH="arm64" ;;
    *) ARCH="$ARCH_RAW" ;;
  esac
}

detect_virt() {
  local dmi=""
  VIRT_TYPE="none"
  IS_KVM=0
  IS_CONTAINER=0
  IS_VM=0
  if have systemd-detect-virt; then
    VIRT_TYPE=$(systemd-detect-virt 2>/dev/null || true)
    [ -n "$VIRT_TYPE" ] || VIRT_TYPE="none"
  elif [ -f /.dockerenv ]; then
    VIRT_TYPE="docker"
  elif [ -f /run/.containerenv ]; then
    VIRT_TYPE="podman"
  fi
  case "$VIRT_TYPE" in
    docker | podman | lxc | lxc-libvirt | systemd-nspawn | openvz | rkt | wsl | proot | pouch | container-other)
      IS_CONTAINER=1
      ;;
  esac
  if [ "$IS_CONTAINER" -eq 0 ] && [ "$VIRT_TYPE" != "none" ]; then
    IS_VM=1
  fi
  if [ "$VIRT_TYPE" = "kvm" ] || [ "$VIRT_TYPE" = "qemu" ]; then
    IS_KVM=1
  fi
  if [ -r /sys/class/dmi/id/sys_vendor ]; then
    dmi+=$(cat /sys/class/dmi/id/sys_vendor 2>/dev/null || true)
  fi
  if [ -r /sys/class/dmi/id/product_name ]; then
    dmi+=" $(cat /sys/class/dmi/id/product_name 2>/dev/null || true)"
  fi
  if [ "$IS_CONTAINER" -eq 0 ]; then
    case "$dmi" in
      *QEMU* | *Qemu* | *KVM* | *Proxmox* | *proxmox*) IS_KVM=1 ;;
    esac
  fi
}

detect_all() {
  detect_os
  detect_arch
  detect_virt
  init_output_style
}

virt_label() {
  local label="$VIRT_TYPE"
  if [ "$IS_KVM" -eq 1 ]; then
    local dmi=""
    if [ -r /sys/class/dmi/id/product_name ]; then
      dmi=$(cat /sys/class/dmi/id/product_name 2>/dev/null || true)
    fi
    if [ -r /sys/class/dmi/id/sys_vendor ]; then
      dmi+=" $(cat /sys/class/dmi/id/sys_vendor 2>/dev/null || true)"
    fi
    case "$dmi" in
      *Proxmox* | *proxmox*) label="kvm (Proxmox VE)" ;;
      *) label="kvm/qemu" ;;
    esac
  fi
  printf '%s' "$label"
}

# --- Validators -------------------------------------------------------------
valid_port() {
  local p="${1:-}"
  [[ "$p" =~ ^[0-9]{1,5}$ ]] && [ "$p" -ge 1 ] && [ "$p" -le 65535 ]
}

valid_ip() {
  local ip="${1:-}"
  [[ "$ip" =~ ^[0-9a-fA-F:.]+$ ]] || return 1
  [[ "$ip" == *.* || "$ip" == *:* ]] || return 1
  return 0
}

valid_hostname() {
  local h="${1:-}"
  [[ "$h" =~ ^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$ ]]
}

valid_proxy_url() {
  local url="${1:-}"
  [[ "$url" =~ ^(https?|socks5h?)://([^/@[:space:]]+@)?(\[[0-9A-Fa-f:]+\]|[^/:@[:space:]]+)(:[0-9]{1,5})?/?$ ]]
}

valid_firewall_port() {
  local entry="${1:-}"
  [[ "$entry" =~ ^[0-9]{1,5}(:[0-9]{1,5})?(/(tcp|udp))?$ ]]
}

current_ssh_client_ip() {
  local ip=""
  if [ -n "${SSH_CONNECTION:-}" ]; then
    ip="${SSH_CONNECTION%% *}"
  elif [ -n "${SSH_CLIENT:-}" ]; then
    ip="${SSH_CLIENT%% *}"
  fi
  if valid_ip "$ip"; then
    printf '%s' "$ip"
  fi
  return 0
}

# --- Memory / CPU / disk info ----------------------------------------------
meminfo_kb() {
  local key="$1"
  awk -v k="$key" '$1 == k ":" { print $2; exit }' /proc/meminfo 2>/dev/null || true
}

ram_total_mb() {
  local kb
  kb=$(meminfo_kb MemTotal)
  kb="${kb:-0}"
  printf '%s' "$((kb / 1024))"
}

ram_available_mb() {
  local kb
  kb=$(meminfo_kb MemAvailable)
  kb="${kb:-0}"
  printf '%s' "$((kb / 1024))"
}

format_mb() {
  local mb="${1:-0}"
  if [ "$mb" -ge 1024 ] 2>/dev/null; then
    awk -v m="$mb" 'BEGIN { printf "%.1f GiB", m / 1024 }'
  else
    printf '%s MiB' "$mb"
  fi
}

cpu_model() {
  local model=""
  if [ -r /proc/cpuinfo ]; then
    model=$(awk -F: '/^model name[[:space:]]*:/ { sub(/^[[:space:]]+/, "", $2); print $2; exit }' /proc/cpuinfo 2>/dev/null || true)
  fi
  [ -n "$model" ] || model=$(uname -p 2>/dev/null || true)
  [ -n "$model" ] || model="unknown"
  printf '%s' "$model"
}

cpu_cores() {
  local n=""
  n=$(nproc 2>/dev/null || true)
  if [ -z "$n" ] && [ -r /proc/cpuinfo ]; then
    n=$(grep -c '^processor' /proc/cpuinfo 2>/dev/null || true)
  fi
  [ -n "$n" ] || n=1
  printf '%s' "$n"
}

disk_root_summary() {
  local out
  out=$(df -Ph / 2>/dev/null | awk 'NR==2 { printf "%s used / %s (%s)", $3, $2, $5 }' || true)
  [ -n "$out" ] || out="unknown"
  printf '%s' "$out"
}

swap_summary() {
  local out
  out=$(awk 'NR > 1 { total += $3; names = names (names ? ", " : "") $1 } END { if (NR > 1) printf "%d MiB (%s)", total / 1024, names; else printf "none" }' /proc/swaps 2>/dev/null || true)
  [ -n "$out" ] || out="unknown"
  printf '%s' "$out"
}

is_zram_active() {
  if [ -r /proc/swaps ] && awk 'NR > 1 && $1 ~ /zram/ { found = 1 } END { exit(found ? 0 : 1) }' /proc/swaps; then
    return 0
  fi
  return 1
}

zram_device_exists() {
  [ -e /sys/block/zram0 ]
}

has_disk_swap() {
  if [ -r /proc/swaps ] && awk 'NR > 1 && $1 !~ /zram/ { found = 1 } END { exit(found ? 0 : 1) }' /proc/swaps; then
    return 0
  fi
  return 1
}

# --- Proxy URL parsing ------------------------------------------------------
# Sets PROXY_SCHEME PROXY_HOST PROXY_PORT PROXY_USER PROXY_PASS PROXY_URL_CLEAN
parse_proxy_url() {
  local url="$1" rest userinfo hostport
  PROXY_SCHEME=""
  PROXY_HOST=""
  PROXY_PORT=""
  PROXY_USER=""
  PROXY_PASS=""
  PROXY_URL_CLEAN=""
  PROXY_URL_NOAUTH=""
  if [[ ! "$url" =~ ^(https?|socks5h?)://(.*)$ ]]; then
    return 1
  fi
  PROXY_SCHEME="${BASH_REMATCH[1]}"
  rest="${BASH_REMATCH[2]}"
  rest="${rest%/}"
  if [[ "$rest" == *@* ]]; then
    userinfo="${rest%@*}"
    hostport="${rest##*@}"
    PROXY_USER="${userinfo%%:*}"
    if [[ "$userinfo" == *:* ]]; then
      PROXY_PASS="${userinfo#*:}"
    fi
  else
    hostport="$rest"
  fi
  if [[ "$hostport" == \[*\]:* ]]; then
    PROXY_HOST="${hostport%]:*}"
    PROXY_HOST="${PROXY_HOST#\[}"
    PROXY_PORT="${hostport##*]:}"
  elif [[ "$hostport" == \[*\] ]]; then
    PROXY_HOST="${hostport#\[}"
    PROXY_HOST="${PROXY_HOST%\]}"
  elif [[ "$hostport" == *:* ]]; then
    PROXY_HOST="${hostport%:*}"
    PROXY_PORT="${hostport##*:}"
  else
    PROXY_HOST="$hostport"
  fi
  case "$PROXY_SCHEME" in
    http) PROXY_PORT="${PROXY_PORT:-80}" ;;
    https) PROXY_PORT="${PROXY_PORT:-443}" ;;
    socks5h | socks5) PROXY_PORT="${PROXY_PORT:-1080}" ;;
  esac
  local host_url="$PROXY_HOST"
  if [[ "$PROXY_HOST" == *:* ]]; then
    host_url="[${PROXY_HOST}]"
  fi
  PROXY_URL_NOAUTH="${PROXY_SCHEME}://${host_url}:${PROXY_PORT}"
  if [ -n "$PROXY_USER" ]; then
    PROXY_URL_CLEAN="${PROXY_SCHEME}://${PROXY_USER}:${PROXY_PASS}@${host_url}:${PROXY_PORT}"
  else
    PROXY_URL_CLEAN="$PROXY_URL_NOAUTH"
  fi
  return 0
}

sh_single_quote() {
  local s="$1"
  printf "'%s'" "${s//\'/\'\\\'\'}"
}

# --- Backups & idempotent file management -----------------------------------
backup_file() {
  local path="$1"
  [ -e "$path" ] || [ -L "$path" ] || return 0
  if [ -n "${BACKED_UP[$path]:-}" ]; then
    return 0
  fi
  if is_dry_run; then
    return 0
  fi
  if [ "$BACKUP_INITIALIZED" -eq 0 ]; then
    mkdir -p "$BACKUP_ROOT"
    BACKUP_INITIALIZED=1
  fi
  local dest="$BACKUP_ROOT/${path#/}"
  mkdir -p "$(dirname "$dest")"
  cp -a "$path" "$dest"
  BACKED_UP["$path"]=1
  log_debug "Backed up $path -> $dest"
  return 0
}

# Compare two regular files byte-for-byte without depending on diffutils/cmp.
files_identical() {
  local a="$1"
  local b="$2"
  [ -f "$b" ] || return 1
  local size_a="" size_b=""
  size_a=$(wc -c <"$a" 2>/dev/null || true)
  size_b=$(wc -c <"$b" 2>/dev/null || true)
  [ -n "$size_a" ] || return 1
  [ "$size_a" = "$size_b" ] || return 1
  [ "$(<"$a")" = "$(<"$b")" ]
}

selinux_relabel_path() {
  local path="$1"
  if have restorecon; then
    restorecon -F "$path" >/dev/null 2>&1 || true
  fi
}

# write_config_file <path> <mode>  (content on stdin)
# Skips identical content. Backs up once per run. Honours dry-run.
# Sets WRITE_CHANGED=0|1.
write_config_file() {
  local path="$1"
  local mode="${2:-0644}"
  local tmp dest_tmp cur_mode=""
  tmp=$(mktemp "${TEMPER_TMPDIR}/write.XXXXXX")
  cat >"$tmp"
  WRITE_CHANGED=0
  if files_identical "$tmp" "$path"; then
    cur_mode=$(stat -c '%a' "$path" 2>/dev/null || true)
    if [ "$cur_mode" != "${mode#0}" ]; then
      WRITE_CHANGED=1
      if is_dry_run; then
        log_info "[dry-run] would chmod $mode $path"
      else
        chmod "$mode" "$path"
        log_info "Adjusted permissions on $path to $mode"
      fi
    else
      log_debug "Unchanged: $path"
    fi
    rm -f "$tmp"
    return 0
  fi
  WRITE_CHANGED=1
  if is_dry_run; then
    log_info "[dry-run] would write $path (mode $mode)"
    rm -f "$tmp"
    return 0
  fi
  if [ ! -e "$path" ] && [ ! -L "$path" ]; then
    CREATED_BY_TEMPER["$path"]=1
  fi
  backup_file "$path"
  mkdir -p "$(dirname "$path")"
  dest_tmp=$(mktemp "$(dirname "$path")/.temper.XXXXXX")
  cat "$tmp" >"$dest_tmp"
  chmod "$mode" "$dest_tmp"
  mv -f "$dest_tmp" "$path"
  selinux_relabel_path "$path"
  rm -f "$tmp"
  log_info "Wrote $path (mode $mode)"
  return 0
}

remove_file() {
  local path="$1"
  [ -e "$path" ] || [ -L "$path" ] || return 0
  if is_dry_run; then
    log_info "[dry-run] would remove $path"
    return 0
  fi
  backup_file "$path"
  rm -f "$path"
  log_info "Removed $path"
  return 0
}

# Restore a file from this run's backup tree (or remove it when it did not
# exist before the run). Used for transactional rollback on validation errors.
restore_from_backup() {
  local path="$1"
  local bak="${BACKUP_ROOT}/${path#/}"
  if [ -n "$BACKUP_ROOT" ] && { [ -e "$bak" ] || [ -L "$bak" ]; }; then
    cp -a "$bak" "$path"
  elif [ -n "${CREATED_BY_TEMPER[$path]:-}" ]; then
    rm -f "$path"
  fi
  return 0
}

# --- Saved config / state ---------------------------------------------------
STATE_LOADED=0
NO_STATE=0
RESET_STATE=0

state_file_path() {
  printf '%s' "${TEMPER_STATE_FILE:-/etc/temper/config.conf}"
}

# Load the saved config into the shell. Explicit environment variables win,
# and --config is sourced later so it wins over the saved values.
state_load() {
  local file
  file=$(state_file_path)
  STATE_LOADED=0
  if [ "$NO_STATE" -eq 1 ]; then
    log_debug "Ignoring saved config (--no-state)"
    return 0
  fi
  if [ "$RESET_STATE" -eq 1 ]; then
    log_debug "Ignoring saved config (--reset-state)"
    return 0
  fi
  if [ ! -r "$file" ]; then
    return 0
  fi
  local -A explicit_snapshot=()
  local k
  for k in "${!TEMPER_ENV_EXPLICIT[@]}"; do
    explicit_snapshot["$k"]="${!k}"
  done
  # shellcheck source=/dev/null
  if ! source "$file"; then
    log_warn "Could not read saved config ${file}; ignoring it"
    return 0
  fi
  for k in "${!explicit_snapshot[@]}"; do
    printf -v "$k" '%s' "${explicit_snapshot[$k]}"
  done
  STATE_LOADED=1
  log_info "Loaded saved config from ${file}"
  return 0
}

# Put explicitly-set environment variables back on top after --config.
apply_explicit_env_overrides() {
  local k
  for k in "${!TEMPER_ENV_EXPLICIT[@]}"; do
    printf -v "$k" '%s' "${TEMPER_ENV_EXPLICIT[$k]}"
  done
  if [ -n "${TEMPER_ENV_EXPLICIT[TEMPER_PROXY_URL]:-}" ] && [ -n "${TEMPER_PROXY_URL:-}" ]; then
    TEMPER_PROXY_ENABLED=1
  fi
  return 0
}

state_reset() {
  local file
  file=$(state_file_path)
  if [ ! -e "$file" ]; then
    log_info "No saved config at ${file}"
  elif is_dry_run; then
    log_info "[dry-run] would delete saved config ${file}"
  else
    rm -f "$file"
    log_ok "Deleted saved config ${file}"
  fi
  if [ "$STATE_LOADED" -eq 1 ]; then
    log_debug "Forgetting the saved config loaded earlier in this run"
  fi
  STATE_LOADED=0
  return 0
}

# Persist the settings users would otherwise have to type again. Secrets are
# excluded on purpose (see README).
state_save() {
  if is_dry_run; then
    log_debug "Not saving config in dry-run mode"
    return 0
  fi
  if [ "$NO_STATE" -eq 1 ]; then
    log_debug "Not saving config (--no-state)"
    return 0
  fi
  local file dir tmp name value
  file=$(state_file_path)
  dir=$(dirname "$file")
  tmp=$(mktemp "${TEMPER_TMPDIR}/state.XXXXXX")
  {
    printf '# temper saved config. Written automatically, root only (mode 0600).\n'
    printf '# Loaded on the next run. Command-line flags and explicit environment variables still win.\n'
    printf 'TEMPER_LAST_RUN=%s\n' "$(sh_single_quote "$(date -u '+%Y-%m-%dT%H:%M:%SZ')")"
    printf 'TEMPER_LAST_MODULES=%s\n' "$(sh_single_quote "${SELECTED_LIST[*]:-}")"
    local -a state_names=()
    mapfile -t state_names < <(compgen -v TEMPER_ | sort -u)
    for name in "${state_names[@]}"; do
      case "$name" in
        TEMPER_ADMIN_PASSWORD | TEMPER_SSH_PUBKEY | TEMPER_DRY_RUN | TEMPER_PROXY_REMOVE | \
          TEMPER_TMPDIR | TEMPER_VERSION | TEMPER_PROGRAM | TEMPER_ENV_EXPLICIT | \
          TEMPER_LAST_RUN | TEMPER_LAST_MODULES) continue ;;
      esac
      value="${!name}"
      printf '%s=%s\n' "$name" "$(sh_single_quote "$value")"
    done
  } >"$tmp"
  if ! mkdir -p "$dir" 2>/dev/null; then
    rm -f "$tmp"
    log_warn "Could not create ${dir} for the saved config"
    return 1
  fi
  if install -m 0600 "$tmp" "$file" 2>/dev/null; then
    selinux_relabel_path "$file"
    log_ok "Saved config to ${file}"
    STATE_LOADED=1
  else
    log_warn "Could not write saved config to ${file}"
    rm -f "$tmp"
    return 1
  fi
  rm -f "$tmp"
  return 0
}

# --- Command execution ------------------------------------------------------
# run_cmd "<description>" <command> [args...]
# Captures output to the log; on failure prints the tail of the output.
run_cmd() {
  local desc="$1"
  shift
  if is_dry_run; then
    log_info "[dry-run] would run (${desc}): $*"
    return 0
  fi
  [ "$#" -gt 0 ] || return 0
  local out rc=0
  out=$(mktemp "${TEMPER_TMPDIR}/cmd.XXXXXX")
  log_info "$desc"
  printf '\n+ [%s] %s\n' "$(date '+%F %T')" "$desc" >>"$LOG_FILE"
  printf '+ %s\n' "$*" >>"$LOG_FILE"
  if "$@" >"$out" 2>&1; then
    cat "$out" >>"$LOG_FILE"
    rm -f "$out"
    return 0
  else
    rc=$?
  fi
  cat "$out" >>"$LOG_FILE"
  log_error "$desc failed (exit $rc)"
  while IFS= read -r line; do
    log_error "  $line"
  done < <(tail -n 25 "$out")
  rm -f "$out"
  return "$rc"
}

ensure_download_tools() {
  local -a missing=()
  if ! have curl; then
    missing+=(curl)
  fi
  if ! pkg_is_installed ca-certificates; then
    missing+=(ca-certificates)
  fi
  if [ "${#missing[@]}" -eq 0 ]; then
    return 0
  fi
  if is_dry_run; then
    log_warn "Download tools missing (${missing[*]}) - dry-run will not install them"
    return 0
  fi
  pm_refresh_once || return 1
  if ! pm_install "${missing[@]}"; then
    log_error "Could not install download tools: ${missing[*]}"
    return 1
  fi
  have curl
}

download_file() {
  local url="$1"
  local dest="$2"
  local rc=0
  if is_dry_run; then
    log_info "[dry-run] would download $url -> $dest"
    return 0
  fi
  if have curl; then
    curl -fsSL --retry 3 --connect-timeout 15 --max-time 600 -o "$dest" "$url" >>"$LOG_FILE" 2>&1 || rc=$?
  elif have wget; then
    wget -q --tries=3 --timeout=15 -O "$dest" "$url" >>"$LOG_FILE" 2>&1 || rc=$?
  elif [ -n "${PKG_MGR:-}" ]; then
    if ! ensure_download_tools || ! have curl; then
      log_error "Could not install curl to download $url"
      return 1
    fi
    curl -fsSL --retry 3 --connect-timeout 15 --max-time 600 -o "$dest" "$url" >>"$LOG_FILE" 2>&1 || rc=$?
  else
    log_error "Neither curl nor wget is available to download $url"
    return 1
  fi
  if [ "$rc" -ne 0 ]; then
    log_error "Failed to download $url (exit $rc)"
    return 1
  fi
  return 0
}

resolve_latest_tag() {
  local repo="$1"
  local effective="" tag=""
  effective=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${repo}/releases/latest" 2>/dev/null || true)
  tag="${effective##*/}"
  if [ -z "$tag" ] || [ "$tag" = "latest" ] || [ "$tag" = "$repo" ]; then
    tag=$(curl -fsSL "https://api.github.com/repos/${repo}/releases/latest" 2>/dev/null | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)
  fi
  [ -n "$tag" ] || return 1
  printf '%s\n' "$tag"
}

# --- Systemd helpers --------------------------------------------------------
service_active() {
  is_systemd && systemctl is-active --quiet "$1" 2>/dev/null
}

service_enabled() {
  is_systemd && systemctl is-enabled --quiet "$1" 2>/dev/null
}

service_enable_now() {
  local unit="$1"
  if ! is_systemd; then
    log_warn "systemd is not running (container/chroot); skipping enable/start of ${unit}"
    return 0
  fi
  run_cmd "Enable and start ${unit}" systemctl enable --now "$unit"
}

# --- Package manager abstraction -------------------------------------------
map_package_name() {
  local pkg="$1"
  if [ "$OS_FAMILY" = "debian" ]; then
    case "$pkg" in
      mtr) printf 'mtr-tiny' ;;
      bind-utils) printf 'dnsutils' ;;
      iproute) printf 'iproute2' ;;
      gnupg2) printf 'gnupg' ;;
      procps-ng) printf 'procps' ;;
      *) printf '%s' "$pkg" ;;
    esac
  else
    case "$pkg" in
      mtr-tiny) printf 'mtr' ;;
      dnsutils) printf 'bind-utils' ;;
      iproute2) printf 'iproute' ;;
      gnupg) printf 'gnupg2' ;;
      procps) printf 'procps-ng' ;;
      *) printf '%s' "$pkg" ;;
    esac
  fi
}

pkg_is_installed() {
  local pkg="$1"
  # RHEL/Fedora minimal images ship curl-minimal, which conflicts with the
  # full curl package but already provides the curl command.
  if [ "$pkg" = "curl" ] && have curl; then
    return 0
  fi
  case "$PKG_MGR" in
    apt)
      dpkg-query -W -f='${Status}\n' "$pkg" 2>/dev/null | grep -q '^install ok installed$'
      ;;
    dnf)
      rpm -q "$pkg" >/dev/null 2>&1
      ;;
    *) return 1 ;;
  esac
}

pm_refresh() {
  case "$PKG_MGR" in
    apt) run_cmd "Refresh APT package index" env DEBIAN_FRONTEND=noninteractive apt-get update -qq ;;
    dnf) run_cmd "Refresh DNF package metadata" dnf -q makecache ;;
    *)
      log_error "No supported package manager found"
      return 1
      ;;
  esac
}

pm_mark_refreshed() {
  PM_REFRESHED=1
}

pm_refresh_force() {
  PM_REFRESHED=0
  pm_refresh
}

pm_refresh_once() {
  if [ "$PM_REFRESHED" -eq 1 ]; then
    return 0
  fi
  if pm_refresh; then
    PM_REFRESHED=1
    return 0
  fi
  return 1
}

set_reboot_required() {
  REBOOT_REQUIRED=1
}

pm_install() {
  [ "$#" -gt 0 ] || return 0
  case "$PKG_MGR" in
    apt)
      run_cmd "Install packages: $*" env DEBIAN_FRONTEND=noninteractive apt-get install -y \
        -o Dpkg::Options::="--force-confdef" -o Dpkg::Options::="--force-confold" "$@"
      ;;
    dnf)
      run_cmd "Install packages: $*" dnf install -y "$@"
      ;;
    *)
      log_error "No supported package manager found"
      return 1
      ;;
  esac
}

# Install packages without weak/recommended dependencies. Used where a
# distro package would otherwise pull in something we do not want (for example
# Debian's podman-docker recommending the legacy python docker-compose).
pm_install_no_recommends() {
  [ "$#" -gt 0 ] || return 0
  case "$PKG_MGR" in
    apt)
      run_cmd "Install packages (no recommends): $*" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        -o Dpkg::Options::="--force-confdef" -o Dpkg::Options::="--force-confold" "$@"
      ;;
    dnf)
      run_cmd "Install packages (weak deps off): $*" dnf install -y --setopt=install_weak_deps=False "$@"
      ;;
    *)
      log_error "No supported package manager found"
      return 1
      ;;
  esac
}

pkg_install_missing() {
  local -a missing=()
  local p mapped
  for p in "$@"; do
    [ -n "$p" ] || continue
    mapped=$(map_package_name "$p")
    if ! pkg_is_installed "$mapped"; then
      missing+=("$mapped")
    fi
  done
  if [ "${#missing[@]}" -eq 0 ]; then
    log_debug "All requested packages are already installed"
    return 0
  fi
  pm_install "${missing[@]}"
}

pkg_install_optional() {
  local p mapped
  for p in "$@"; do
    [ -n "$p" ] || continue
    mapped=$(map_package_name "$p")
    if pkg_is_installed "$mapped"; then
      continue
    fi
    if pm_install "$mapped"; then
      log_ok "Installed optional package: $mapped"
    else
      log_warn "Optional package not available: $mapped (continuing)"
    fi
  done
  return 0
}
