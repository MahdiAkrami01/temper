# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 30-packages.sh - essential sysadmin tools, lsd (global config for ALL users)
#                  and global aliases (/etc/profile.d/aliases.sh)
# ---------------------------------------------------------------------------

LSD_CONFIG_CANONICAL="/etc/lsd/config.yaml"

lsd_config_content() {
  cat <<'LSD_CONFIG_EOF'
# == Classic ==
# This is a shorthand to override some of the options to be backwards compatible
# with `ls`. It affects the "color"->"when", "sorting"->"dir-grouping", "date"
# and "icons"->"when" options.
# Possible values: false, true
classic: false

# == Blocks ==
# This specifies the columns and their order when using the long and the tree
# layout.
# Possible values: permission, user, group, context, size, date, name, inode, links, git
blocks:
  - permission
  - user
  - group
  - size
  - date
  - name

# == Color ==
# This has various color options. (Will be expanded in the future.)
color:
  # When to colorize the output.
  # When "classic" is set, this is set to "never".
  # Possible values: never, auto, always
  when: auto
  # How to colorize the output.
  # When "classic" is set, this is set to "no-color".
  # Possible values: default, custom
  # When "custom" is set, lsd will look in the config directory for `colors.yaml`.
  theme: default

# == Date ==
# This specifies the date format for the date column. The freeform format
# accepts a strftime like string.
# When "classic" is set, this is set to "date".
# Possible values: date, locale, relative, '+<date_format>'
# `date_format` will be a `strftime` formatted value. e.g. `date: '+%d %b %y %X'` will give you a date like this: 17 Jun 21 20:14:55
date: '+%Y/%m/%d %H:%M:%S'

# == Dereference ==
# Whether to dereference symbolic links.
# Possible values: false, true
dereference: false

# == Display ==
# What items to display. Do not specify this for the default behavior.
# Possible values: all, almost-all, directory-only
display: all

# == Icons ==
icons:
  # When to use icons.
  # When "classic" is set, this is set to "never".
  # Possible values: always, auto, never
  when: auto
  # Which icon theme to use.
  # Possible values: fancy, unicode
  theme: unicode
  # Separator between icon and the name
  # Default to 1 space
  separator: " "

# == Ignore Globs ==
# A list of globs to ignore when listing.
# ignore-globs:
#   - .git

# == Indicators ==
# Whether to add indicator characters to certain listed files.
# Possible values: false, true
indicators: false

# == Layout ==
# Which layout to use. "oneline" might be a bit confusing here and should be
# called "one-per-line". It might be changed in the future.
# Possible values: grid, tree, oneline
layout: grid

# == Recursion ==
recursion:
  # Whether to enable recursion.
  # Possible values: false, true
  enabled: false
  # How deep the recursion should go. This has to be a positive integer. Leave
  # it unspecified for (virtually) infinite.
  # depth: 3

# == Size ==
# Specifies the format of the size column.
# Possible values: default, short, bytes
size: default

# == Permission ==
# Specify the format of the permission column
# Possible value: rwx, octal, attributes (windows only), disable
# permission: rwx

# == Sorting ==
sorting:
  # Specify what to sort by.
  # Possible values: extension, name, time, size, version
  column: name
  # Whether to reverse the sorting.
  # Possible values: false, true
  reverse: false
  # Whether to group directories together and where.
  # When "classic" is set, this is set to "none".
  # Possible values: first, last, none
  dir-grouping: first

# == No Symlink ==
# Whether to omit showing symlink targets
# Possible values: false, true
no-symlink: false

# == Total size ==
# Whether to display the total size of directories.
# Possible values: false, true
total-size: false

# == Hyperlink ==
# Attach hyperlink to filenames
# Possible values: always, auto, never
hyperlink: never

# == Symlink arrow ==
# Specifies how the symlink arrow display, chars in both ascii and utf8
symlink-arrow: ⇒

# == Header ==
# Whether to display block headers.
# Possible values: false, true
header: false

# == Literal ==
# Whether to show quotes on filenames.
# Possible values: false, true
literal: false

# == Truncate owner ==
# How to truncate the username and group names for a file if they exceed a certain
# number of characters.
truncate-owner:
  # Number of characters to keep. By default, no truncation is done (empty value).
  after:
  # String to be appended to a name if truncated.
  marker: ""
LSD_CONFIG_EOF
}

packages_install_essentials() {
  local -a required=()
  local -a optional=()
  local -a extras=()
  local item mapped

  pm_refresh_once || return 1

  local -a requested=()
  IFS=',' read -r -a requested <<<"$TEMPER_PACKAGES"
  for item in "${requested[@]}"; do
    item=$(trim "$item")
    [ -n "$item" ] || continue
    case "$item" in
      btop) optional+=("btop") ;;
      *) required+=("$item") ;;
    esac
  done
  if [ -n "${TEMPER_EXTRA_PACKAGES:-}" ]; then
    read -r -a extras <<<"${TEMPER_EXTRA_PACKAGES//,/ }"
    for item in "${extras[@]}"; do
      item=$(trim "$item")
      [ -n "$item" ] || continue
      required+=("$item")
    done
  fi

  if [ "${#required[@]}" -gt 0 ]; then
    if ! pkg_install_missing "${required[@]}"; then
      log_warn "Batch install failed; retrying packages individually"
      for item in "${required[@]}"; do
        mapped=$(map_package_name "$item")
        if pkg_is_installed "$mapped"; then
          continue
        fi
        if pm_install "$mapped"; then
          log_ok "Installed package: $mapped"
        else
          log_warn "Could not install required package: $mapped (continuing)"
        fi
      done
    fi
  fi
  if [ "${#optional[@]}" -gt 0 ]; then
    pkg_install_optional "${optional[@]}"
  fi
  log_ok "Essential package installation complete"
  return 0
}

# --- lsd installation -------------------------------------------------------
install_lsd_from_github() {
  local tag="${1:-latest}"
  local arch_name="" asset api_url api_json tmpdir tarball digest expected actual bin

  case "$ARCH" in
    amd64) arch_name="x86_64" ;;
    arm64) arch_name="aarch64" ;;
    *)
      log_error "Unsupported architecture for lsd release binary: ${ARCH}"
      return 1
      ;;
  esac
  if is_dry_run; then
    log_info "[dry-run] would download the official lsd release binary (${arch_name}) and verify its SHA-256 digest"
    return 0
  fi
  ensure_download_tools || return 1
  if [ "$tag" = "latest" ]; then
    if ! tag=$(resolve_latest_tag "lsd-rs/lsd"); then
      log_error "Could not resolve the latest lsd release tag"
      return 1
    fi
  fi
  asset="lsd-${tag}-${arch_name}-unknown-linux-gnu.tar.gz"
  api_url="https://api.github.com/repos/lsd-rs/lsd/releases/tags/${tag}"
  tmpdir=$(mktemp -d "${TEMPER_TMPDIR}/lsd.XXXXXX")
  tarball="${tmpdir}/${asset}"
  api_json="${tmpdir}/release.json"

  if ! download_file "https://github.com/lsd-rs/lsd/releases/download/${tag}/${asset}" "$tarball"; then
    rm -rf "$tmpdir"
    return 1
  fi
  if ! download_file "$api_url" "$api_json"; then
    log_error "Could not fetch lsd release metadata for checksum verification"
    rm -rf "$tmpdir"
    return 1
  fi
  digest=$(jq -r --arg name "$asset" '.assets[] | select(.name == $name) | .digest // empty' "$api_json" 2>/dev/null || true)
  if [[ ! "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]; then
    log_error "No SHA-256 digest published for ${asset}; refusing unverified install"
    rm -rf "$tmpdir"
    return 1
  fi
  expected="${digest#sha256:}"
  actual=$(sha256sum "$tarball" | awk '{print $1}')
  if [ "$expected" != "$actual" ]; then
    log_error "Checksum mismatch for ${asset} (expected ${expected}, got ${actual})"
    rm -rf "$tmpdir"
    return 1
  fi
  log_ok "Verified lsd ${tag} SHA-256 checksum"
  if ! tar -xzf "$tarball" -C "$tmpdir"; then
    log_error "Failed to extract ${asset}"
    rm -rf "$tmpdir"
    return 1
  fi
  bin="${tmpdir}/lsd-${tag}-${arch_name}-unknown-linux-gnu/lsd"
  if [ ! -f "$bin" ]; then
    bin=$(find "$tmpdir" -type f -name lsd 2>/dev/null | head -n 1 || true)
  fi
  if [ -z "$bin" ] || [ ! -f "$bin" ]; then
    log_error "lsd binary not found inside ${asset}"
    rm -rf "$tmpdir"
    return 1
  fi
  install -m 0755 "$bin" /usr/local/bin/lsd
  selinux_relabel_path /usr/local/bin/lsd
  hash -r 2>/dev/null || true
  rm -rf "$tmpdir"
  log_ok "Installed lsd ${tag} to /usr/local/bin/lsd"
  return 0
}

# Returns 0 when the installed lsd binary accepts the shared lsd configuration.
lsd_supports_shared_config() {
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/lsdcheck.XXXXXX")
  lsd_config_content >"$tmp"
  if lsd --config-file "$tmp" --color=never -l / >/dev/null 2>&1; then
    rm -f "$tmp"
    return 0
  fi
  rm -f "$tmp"
  return 1
}

install_lsd() {
  if ! is_true "$TEMPER_INSTALL_LSD"; then
    log_info "lsd installation disabled (TEMPER_INSTALL_LSD=0)"
    return 0
  fi
  if have lsd; then
    log_ok "lsd already installed: $(lsd --version 2>/dev/null | head -n 1 || true)"
    return 0
  fi
  if is_dry_run; then
    log_info "[dry-run] would install lsd (native package if available, otherwise verified official GitHub release binary)"
    return 0
  fi
  log_info "Installing lsd"
  if pm_refresh_once && pm_install lsd && have lsd; then
    if lsd_supports_shared_config; then
      log_ok "Installed lsd from native repositories"
      return 0
    fi
    log_warn "Native lsd ($(lsd --version 2>/dev/null | head -n 1 || true)) cannot parse the shared config; installing the official release binary in /usr/local/bin instead"
  else
    log_warn "lsd is not available from native repositories; falling back to official GitHub release"
  fi
  if ! have jq; then
    if ! pm_install jq; then
      log_error "jq is required to verify the lsd release checksum"
      return 1
    fi
  fi
  install_lsd_from_github "$TEMPER_LSD_VERSION"
}

lsd_ensure_user_symlink() {
  local user="$1"
  local home="$2"
  local canonical="$LSD_CONFIG_CANONICAL"
  local cfgdir="${home}/.config"
  local dir="${cfgdir}/lsd"
  local link="${dir}/config.yaml"
  local group=""

  if [ -L "$link" ] && [ "$(readlink "$link" 2>/dev/null || true)" = "$canonical" ]; then
    if ! is_dry_run; then
      group=$(id -gn "$user" 2>/dev/null || printf '%s' "$user")
      chown -h "${user}:${group}" "$link" 2>/dev/null || true
    fi
    return 0
  fi
  if is_dry_run; then
    log_info "[dry-run] would link ${link} -> ${canonical} (owner ${user})"
    return 0
  fi
  group=$(id -gn "$user" 2>/dev/null || printf '%s' "$user")
  if [ -e "$link" ] || [ -L "$link" ]; then
    backup_file "$link"
    rm -f "$link"
  fi
  if [ ! -d "$cfgdir" ]; then
    mkdir -p "$cfgdir"
    chown "${user}:${group}" "$cfgdir" 2>/dev/null || true
  fi
  if [ ! -d "$dir" ]; then
    mkdir -p "$dir"
    chown "${user}:${group}" "$dir" 2>/dev/null || true
  fi
  ln -sfn "$canonical" "$link"
  chown -h "${user}:${group}" "$link" 2>/dev/null || true
  log_debug "Linked ${link} -> ${canonical} (${user}:${group})"
  return 0
}

deploy_lsd_config() {
  local target="${TEMPER_LSD_CONFIG_PATH:-$LSD_CONFIG_CANONICAL}"
  local canonical="$LSD_CONFIG_CANONICAL"
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/lsdcfg.XXXXXX")
  lsd_config_content >"$tmp"

  write_config_file "$canonical" 0644 <"$tmp"
  write_config_file "/etc/xdg/lsd/config.yaml" 0644 <"$tmp"
  if [ "$target" != "$canonical" ] && [ "$target" != "/etc/xdg/lsd/config.yaml" ]; then
    write_config_file "$target" 0644 <"$tmp"
  fi
  rm -f "$tmp"

  # root
  lsd_ensure_user_symlink root /root

  # /etc/skel for all future users
  local skel_link="/etc/skel/.config/lsd/config.yaml"
  if is_dry_run; then
    log_info "[dry-run] would link ${skel_link} -> ${canonical}"
  else
    if [ -e "$skel_link" ] || [ -L "$skel_link" ]; then
      backup_file "$skel_link"
      rm -f "$skel_link"
    fi
    mkdir -p /etc/skel/.config/lsd
    ln -sfn "$canonical" "$skel_link"
  fi

  # every existing human user (passwd: name:passwd:uid:gid:gecos:home:shell)
  local name _pass uid _gid _gecos home shell
  while IFS=: read -r name _pass uid _gid _gecos home shell; do
    [ "$name" = "root" ] && continue
    [ -n "$home" ] || continue
    [ -d "$home" ] || continue
    case "$shell" in
      */nologin | */false | */sync | */shutdown | */halt | "") continue ;;
    esac
    if [ "$uid" -ge 1000 ] 2>/dev/null; then
      lsd_ensure_user_symlink "$name" "$home"
    fi
  done </etc/passwd

  if have lsd && ! is_dry_run; then
    local errfile="${TEMPER_TMPDIR}/lsd-verify.err"
    if lsd --config-file "$canonical" --color=never -l / >/dev/null 2>"$errfile"; then
      log_ok "Verified lsd reads ${canonical} without errors"
    else
      log_warn "lsd reported an issue while reading ${canonical}: $(head -n 1 "$errfile" 2>/dev/null || true)"
    fi
  fi
  return 0
}

# --- Global aliases ---------------------------------------------------------
deploy_global_aliases() {
  write_config_file "$TEMPER_ALIASES_FILE" 0644 <<'ALIASES_EOF'
# Managed by temper - global shell aliases (bash & zsh compatible).
# Every alias is guarded so it only exists when its command is available.
# SPDX-License-Identifier: AGPL-3.0-or-later

# Only prefix privileged commands when we are not root and sudo exists.
_temper_sudo=""
if [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1; then
    _temper_sudo="sudo "
fi

if command -v sudo >/dev/null 2>&1; then
    alias sudo='sudo '
fi

if command -v lsd >/dev/null 2>&1; then
    alias ls='lsd --config-file /etc/lsd/config.yaml'
    alias l='ls -l'
    alias la='ls -la'
    alias lt='ls --tree'
else
    alias l='ls -l'
    alias la='ls -la'
    alias lt='ls -ltr'
fi

if command -v ss >/dev/null 2>&1; then
    alias ports="${_temper_sudo}ss -tupln"
elif command -v netstat >/dev/null 2>&1; then
    alias ports="${_temper_sudo}netstat -tupln"
fi

if command -v apt-get >/dev/null 2>&1; then
    alias update="${_temper_sudo}apt update && ${_temper_sudo}apt full-upgrade -y && ${_temper_sudo}apt autoremove -y && ${_temper_sudo}apt clean -y"
elif command -v dnf >/dev/null 2>&1; then
    alias update="${_temper_sudo}dnf upgrade -y && ${_temper_sudo}dnf autoremove -y && ${_temper_sudo}dnf clean all"
fi

if command -v curl >/dev/null 2>&1; then
    alias ipp='curl ip-api.com -v'
fi

if command -v firewall-cmd >/dev/null 2>&1; then
    alias fwd="${_temper_sudo}firewall-cmd --list-all"
    alias fwdstart="${_temper_sudo}systemctl restart firewalld"
    alias fwdstop="${_temper_sudo}systemctl stop firewalld"
    alias fwdstatus="${_temper_sudo}systemctl status firewalld"
    alias fwdreload="${_temper_sudo}firewall-cmd --reload"
fi

if command -v ufw >/dev/null 2>&1; then
    alias fw="${_temper_sudo}ufw status verbose"
    alias fwreload="${_temper_sudo}ufw reload"
fi

if command -v proxychains4 >/dev/null 2>&1; then
    alias proxy="${_temper_sudo}proxychains4"
elif command -v proxychains >/dev/null 2>&1; then
    alias proxy="${_temper_sudo}proxychains"
fi

unset _temper_sudo
ALIASES_EOF
}

# Make zsh login/interactive shells pick up the same aliases when zsh is present.
deploy_zsh_alias_hook() {
  local rc_file tmp
  for rc_file in /etc/zsh/zshrc /etc/zshrc; do
    [ -f "$rc_file" ] || continue
    if grep -q '^# >>> temper aliases >>>' "$rc_file" 2>/dev/null; then
      log_debug "zsh alias hook already present in ${rc_file}"
      continue
    fi
    if is_dry_run; then
      log_info "[dry-run] would add aliases source hook to ${rc_file}"
      continue
    fi
    tmp=$(mktemp "${TEMPER_TMPDIR}/zshrc.XXXXXX")
    cat "$rc_file" >"$tmp"
    {
      printf '\n# >>> temper aliases >>>\n'
      printf 'if [ -r %s ]; then\n    . %s\nfi\n' "$TEMPER_ALIASES_FILE" "$TEMPER_ALIASES_FILE"
      printf '# <<< temper aliases <<<\n'
    } >>"$tmp"
    write_config_file "$rc_file" 0644 <"$tmp"
    rm -f "$tmp"
    log_info "Added global aliases hook to ${rc_file}"
  done
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_packages_configure() {
  local choice="" val=""
  while true; do
    if ! choice=$(tui_hub "Package & shell settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." \
      "extra" "Extra packages ........ [${TEMPER_EXTRA_PACKAGES:-none}]" \
      "lsd" "lsd global config ..... [$(tui_state "$TEMPER_INSTALL_LSD")]" \
      "aliases" "Global aliases ........ [$(tui_state "$TEMPER_INSTALL_ALIASES")]"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      extra)
        if ! val=$(tui_inputbox "Extra packages" "Extra packages to install (space-separated, optional):" "$TEMPER_EXTRA_PACKAGES"); then
          return 1
        fi
        TEMPER_EXTRA_PACKAGES="$val"
        ;;
      lsd)
        if ! tui_ask_bool TEMPER_INSTALL_LSD "lsd" \
          "Install lsd and deploy the shared config for root, /etc/skel and every existing human user?

- /etc/lsd/config.yaml and /etc/xdg/lsd/config.yaml
- ~/.config/lsd/config.yaml symlinks (root, existing users, future users)" \
          "$(tui_def_bool "$TEMPER_INSTALL_LSD")"; then
          return 1
        fi
        ;;
      aliases)
        if ! tui_ask_bool TEMPER_INSTALL_ALIASES "Global aliases" \
          "Deploy ${TEMPER_ALIASES_FILE} with distro-safe aliases for bash and zsh?" \
          "$(tui_def_bool "$TEMPER_INSTALL_ALIASES")"; then
          return 1
        fi
        ;;
    esac
  done
}

module_packages_summary() {
  printf '  Essentials: %s\n' "$TEMPER_PACKAGES"
  if [ -n "${TEMPER_EXTRA_PACKAGES:-}" ]; then
    printf '  Extra packages: %s\n' "$TEMPER_EXTRA_PACKAGES"
  fi
  printf '  lsd: %s (version %s, global config %s)\n' "$(tui_state "$TEMPER_INSTALL_LSD")" "$TEMPER_LSD_VERSION" "$LSD_CONFIG_CANONICAL"
  printf '  Global aliases: %s (%s)\n' "$(tui_state "$TEMPER_INSTALL_ALIASES")" "$TEMPER_ALIASES_FILE"
}

# --- Module entry point -----------------------------------------------------
module_packages_run() {
  local rc=0
  packages_install_essentials || rc=1
  if is_true "$TEMPER_INSTALL_LSD"; then
    if install_lsd; then
      deploy_lsd_config || rc=1
    else
      log_warn "lsd installation failed; skipping lsd configuration"
      rc=1
    fi
  fi
  if is_true "$TEMPER_INSTALL_ALIASES"; then
    deploy_global_aliases
    deploy_zsh_alias_hook
  fi
  return "$rc"
}
