# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 90-containers.sh - container runtime choice:
#   - Docker CE (official Docker repository)
#   - Podman + official Docker Compose (never podman-compose)
# ---------------------------------------------------------------------------

DOCKER_COMPOSE_BIN="/usr/local/bin/docker-compose"
COMPOSE_BIN_EFFECTIVE=""

containers_validate_runtime() {
  case "${TEMPER_CONTAINER_RUNTIME,,}" in
    none | docker | podman) return 0 ;;
    *)
      log_error "Invalid TEMPER_CONTAINER_RUNTIME '${TEMPER_CONTAINER_RUNTIME}' (none | docker | podman)"
      return 1
      ;;
  esac
}

# --- Docker CE --------------------------------------------------------------
docker_repo_distro_id() {
  if [ "$OS_FAMILY" = "debian" ]; then
    case "$OS_ID" in
      debian) printf 'debian' ;;
      *) printf 'ubuntu' ;;
    esac
  else
    case "$OS_ID" in
      rhel) printf 'rhel' ;;
      fedora) printf 'fedora' ;;
      *) printf 'centos' ;;
    esac
  fi
}

docker_install_packages() {
  case "${TEMPER_DOCKER_REPO,,}" in
    official) docker_install_official ;;
    distro) docker_install_distro ;;
    *)
      log_error "Invalid TEMPER_DOCKER_REPO '${TEMPER_DOCKER_REPO}' (official | distro)"
      return 1
      ;;
  esac
}

docker_install_official() {
  if have docker && pkg_is_installed docker-ce && docker compose version >/dev/null 2>&1; then
    log_ok "Docker CE and the Compose plugin are already installed"
    return 0
  fi
  local repo_id=""
  repo_id=$(docker_repo_distro_id)
  pm_refresh_once || return 1

  if [ "$OS_FAMILY" = "debian" ]; then
    local codename="${OS_VERSION_CODENAME:-}"
    if [ -z "$codename" ] && have lsb_release; then
      codename=$(lsb_release -sc 2>/dev/null || true)
    fi
    if [[ ! "$codename" =~ ^[a-z]+$ ]]; then
      log_error "Cannot determine a valid ${OS_ID} codename for the Docker APT repository"
      return 1
    fi
    local dpkg_arch="${ARCH}"
    if have dpkg; then
      dpkg_arch=$(dpkg --print-architecture 2>/dev/null || printf '%s' "$ARCH")
    fi
    local keyring="/etc/apt/keyrings/docker.asc"
    local key_tmp=""
    key_tmp=$(mktemp "${TEMPER_TMPDIR}/dockergpg.XXXXXX")
    if is_dry_run; then
      log_info "[dry-run] would download Docker GPG key to ${keyring}, add ${repo_id}/${codename} APT repo and install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin"
      return 0
    fi
    pkg_install_optional ca-certificates curl gnupg
    if ! download_file "https://download.docker.com/linux/${repo_id}/gpg" "$key_tmp"; then
      rm -f "$key_tmp"
      return 1
    fi
    mkdir -p /etc/apt/keyrings
    install -m 0644 "$key_tmp" "$keyring"
    rm -f "$key_tmp"
    write_config_file "/etc/apt/sources.list.d/docker.list" 0644 <<EOF
deb [arch=${dpkg_arch} signed-by=${keyring}] https://download.docker.com/linux/${repo_id} ${codename} stable
EOF
    pm_refresh_force || return 1
    pm_install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin || return 1
  else
    if is_dry_run; then
      log_info "[dry-run] would configure the official Docker CE repository (${repo_id}) and install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin"
      return 0
    fi
    pkg_install_optional dnf-plugins-core
    local repo_tmp=""
    repo_tmp=$(mktemp "${TEMPER_TMPDIR}/dockerrepo.XXXXXX")
    if ! download_file "https://download.docker.com/linux/${repo_id}/docker-ce.repo" "$repo_tmp"; then
      rm -f "$repo_tmp"
      return 1
    fi
    if grep -q '^\[docker-ce-stable\]' "$repo_tmp"; then
      write_config_file "/etc/yum.repos.d/docker-ce.repo" 0644 <"$repo_tmp"
    else
      log_warn "Downloaded Docker repository file did not look like a repo file; installing via dnf config-manager"
      if ! run_cmd "Add Docker CE repository" dnf config-manager --add-repo "https://download.docker.com/linux/${repo_id}/docker-ce.repo"; then
        rm -f "$repo_tmp"
        return 1
      fi
    fi
    rm -f "$repo_tmp"
    pm_refresh_force || return 1
    pm_install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin || return 1
  fi
  if ! have docker; then
    log_error "Docker CE installation did not produce a docker binary"
    return 1
  fi
  if ! docker compose version >/dev/null 2>&1; then
    log_warn "Docker CLI installed, but 'docker compose' plugin is not responding"
  fi
  log_ok "Docker CE installed"
  return 0
}

docker_install_distro() {
  if is_dry_run; then
    log_info "[dry-run] would install distro Docker packages (docker.io + compose) from ${PKG_MGR}"
    return 0
  fi
  if [ "$OS_FAMILY" = "debian" ]; then
    if have docker && have docker-compose; then
      log_ok "Distro Docker packages are already installed"
      return 0
    fi
    pm_refresh_once || return 1
    pm_install docker.io || return 1
    pkg_install_optional docker-compose-v2
    if ! docker compose version >/dev/null 2>&1 && have docker-compose; then
      compose_ensure_cli_plugin "$(command -v docker-compose)"
    fi
  else
    if have docker; then
      log_ok "Distro Docker packages are already installed"
      return 0
    fi
    pm_refresh_once || return 1
    if ! pm_install docker; then
      log_error "Native Docker is not available in the configured RedHat repositories; use TEMPER_DOCKER_REPO=official"
      return 1
    fi
  fi
  if ! have docker; then
    log_error "Distro Docker installation did not produce a docker binary"
    return 1
  fi
  if docker --version 2>/dev/null | grep -qi podman; then
    log_warn "The native 'docker' on this distro is the Podman Docker shim (podman-docker), not Docker Engine"
  fi
  log_ok "Docker installed from distro packages"
  return 0
}

docker_write_daemon_json() {
  local path="/etc/docker/daemon.json"
  if ! have jq; then
    if ! pm_install jq; then
      log_error "jq is required to merge ${path} safely"
      return 1
    fi
  fi
  local lr_json="false" up_json="false"
  if is_true "$TEMPER_DOCKER_LIVE_RESTORE"; then lr_json="true"; fi
  if is_true "$TEMPER_DOCKER_USERLAND_PROXY"; then up_json="true"; fi
  local tmp
  tmp=$(mktemp "${TEMPER_TMPDIR}/daemonjson.XXXXXX")
  if [ -f "$path" ] && [ -s "$path" ]; then
    if ! jq -e . "$path" >/dev/null 2>&1; then
      log_error "Existing ${path} is not valid JSON; refusing to overwrite it"
      rm -f "$tmp"
      return 1
    fi
    if ! jq --arg mls "$TEMPER_DOCKER_LOG_MAX_SIZE" --arg mnf "$TEMPER_DOCKER_LOG_MAX_FILE" \
      --argjson lr "$lr_json" --argjson up "$up_json" \
      '. + {
         "log-driver": "json-file",
         "log-opts": ((.["log-opts"] // {}) + {"max-size": $mls, "max-file": $mnf}),
         "live-restore": $lr,
         "userland-proxy": $up
       }' "$path" >"$tmp"; then
      log_error "Failed to merge ${path} with jq"
      rm -f "$tmp"
      return 1
    fi
  else
    jq -n --arg mls "$TEMPER_DOCKER_LOG_MAX_SIZE" --arg mnf "$TEMPER_DOCKER_LOG_MAX_FILE" \
      --argjson lr "$lr_json" --argjson up "$up_json" \
      '{
         "log-driver": "json-file",
         "log-opts": {"max-size": $mls, "max-file": $mnf},
         "live-restore": $lr,
         "userland-proxy": $up
       }' >"$tmp"
  fi
  write_config_file "$path" 0644 <"$tmp"
  rm -f "$tmp"
  return 0
}

docker_configure() {
  docker_install_packages || return 1
  if is_dry_run; then
    log_info "[dry-run] would merge /etc/docker/daemon.json (json-file max-size=${TEMPER_DOCKER_LOG_MAX_SIZE} max-file=${TEMPER_DOCKER_LOG_MAX_FILE}, live-restore=${TEMPER_DOCKER_LIVE_RESTORE}, userland-proxy=${TEMPER_DOCKER_USERLAND_PROXY}), enable and start docker.service"
    return 0
  fi
  docker_write_daemon_json || return 1
  local daemon_changed="$WRITE_CHANGED"

  if is_systemd; then
    if service_active docker.service; then
      if [ "$daemon_changed" -eq 1 ]; then
        run_cmd "Restart docker to apply daemon.json" systemctl restart docker.service || return 1
      else
        log_debug "docker is already active with the configured daemon.json"
      fi
    else
      run_cmd "Enable and start docker.service" systemctl enable --now docker.service || return 1
    fi
    if [ -f "/etc/systemd/system/temper-docker-firewall.service" ] && is_true "$TEMPER_FIREWALL_DOCKER_PROTECT"; then
      run_cmd "Reload systemd manager configuration" systemctl daemon-reload || true
      run_cmd "Enable temper-docker-firewall.service" systemctl enable temper-docker-firewall.service || log_warn "Could not enable temper-docker-firewall.service"
      if ! run_cmd "Start temper-docker-firewall.service (DOCKER-USER guard)" systemctl start temper-docker-firewall.service; then
        log_warn "DOCKER-USER guard failed to start; inspect: systemctl status temper-docker-firewall.service"
      fi
    fi
  else
    log_warn "systemd is not running (container/chroot); docker installed but not started"
  fi

  if is_true "$TEMPER_DOCKER_GROUP"; then
    local target_user="${ADMIN_USER_EFFECTIVE:-${TEMPER_ADMIN_USER:-}}"
    if [ -n "$target_user" ] && user_exists "$target_user"; then
      if id -nG "$target_user" 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
        log_debug "${target_user} is already in the docker group"
      else
        run_cmd "Add ${target_user} to docker group" usermod -aG docker "$target_user" || log_warn "Could not add ${target_user} to docker group"
      fi
    fi
  fi
  log_ok "Docker CE configured (daemon.json log rotation, live-restore, no userland proxy)"
  return 0
}

# --- Podman + official Docker Compose ---------------------------------------
toml_engine_set() {
  local file="$1"
  shift
  local kv tmp pair
  kv=$(mktemp "${TEMPER_TMPDIR}/tomlkv.XXXXXX")
  for pair in "$@"; do
    printf '%s\n' "$pair" >>"$kv"
  done
  tmp=$(mktemp "${TEMPER_TMPDIR}/tomlout.XXXXXX")
  if [ -f "$file" ]; then
    awk -v kvfile="$kv" '
      BEGIN {
        while ((getline line < kvfile) > 0) {
          idx = index(line, "=")
          if (idx > 0) {
            k = substr(line, 1, idx - 1)
            v = substr(line, idx + 1)
            keys[k] = v
            order[++n] = k
          }
        }
        close(kvfile)
        ineng = 0; seen = 0; done = 0
      }
      function emit(   i) {
        for (i = 1; i <= n; i++) print order[i] " = " keys[order[i]]
      }
      {
        line = $0
        if (line ~ /^[[:space:]]*\[.*\][[:space:]]*$/) {
          if (ineng && !done) { emit(); done = 1 }
          if (line ~ /^[[:space:]]*\[engine\][[:space:]]*$/) { ineng = 1; seen = 1 } else { ineng = 0 }
          print line
          next
        }
        if (ineng && line ~ /^[[:space:]]*[A-Za-z0-9_.-]+[[:space:]]*=/) {
          tmp = line
          sub(/^[[:space:]]*/, "", tmp)
          sub(/[[:space:]]*=.*$/, "", tmp)
          if (tmp in keys) next
        }
        print line
      }
      END {
        if (ineng && !done) { emit(); done = 1 }
        if (!seen) { print "[engine]"; emit() }
      }
    ' "$file" >"$tmp"
  else
    {
      printf '[engine]\n'
      awk -F= '{ idx = index($0, "="); k = substr($0, 1, idx - 1); v = substr($0, idx + 1); print k " = " v }' "$kv"
    } >"$tmp"
  fi
  write_config_file "$file" 0644 <"$tmp"
  rm -f "$kv" "$tmp"
  return 0
}

toml_top_set() {
  local file="$1"
  local key="$2"
  local value="$3"
  local tmp cleaned
  tmp=$(mktemp "${TEMPER_TMPDIR}/tomltop.XXXXXX")
  cleaned=$(mktemp "${TEMPER_TMPDIR}/tomlclean.XXXXXX")
  if [ -f "$file" ]; then
    awk -v key="$key" '
      BEGIN { intable = 0 }
      /^[[:space:]]*\[/ { intable = 1 }
      {
        if (!intable && $0 ~ ("^[[:space:]]*" key "[[:space:]]*=")) next
        print
      }
    ' "$file" >"$cleaned"
    {
      printf '%s = %s\n' "$key" "$value"
      cat "$cleaned"
    } >"$tmp"
  else
    printf '%s = %s\n' "$key" "$value" >"$tmp"
  fi
  write_config_file "$file" 0644 <"$tmp"
  rm -f "$tmp" "$cleaned"
  return 0
}

# First *-backports suite configured in APT sources (classic or deb822), if any.
podman_backports_suite() {
  local suite=""
  suite=$(grep -hsE '^[[:space:]]*deb(-src)?[[:space:]]' /etc/apt/sources.list /etc/apt/sources.list.d/*.list 2>/dev/null |
    awk '{ for (i = 1; i <= NF; i++) if ($i ~ /-backports\/?$/) { sub(/\/$/, "", $i); print $i; exit } }' || true)
  if [ -z "$suite" ]; then
    suite=$(grep -hisE '^[[:space:]]*suites:' /etc/apt/sources.list.d/*.sources 2>/dev/null |
      sed 's/^[Ss]uites:[[:space:]]*//' | tr ' ' '\n' | grep -m1 -- '-backports$' || true)
  fi
  printf '%s' "$suite"
}

podman_install_packages() {
  local repo_mode="${TEMPER_PODMAN_REPO,,}"
  if [ "$repo_mode" != "distro" ] && [ "$repo_mode" != "backports" ]; then
    log_error "Invalid TEMPER_PODMAN_REPO '${TEMPER_PODMAN_REPO}' (distro | backports)"
    return 1
  fi
  if is_dry_run; then
    log_info "[dry-run] would install podman, slirp4netns, fuse-overlayfs and optional passt (never podman-compose), repo=${repo_mode}"
    return 0
  fi
  if have podman && have slirp4netns; then
    log_debug "Podman and slirp4netns already installed"
  else
    pm_refresh_once || return 1
    local -a podman_pkgs=(podman slirp4netns fuse-overlayfs)
    if [ "$OS_FAMILY" = "debian" ]; then
      podman_pkgs+=(uidmap)
    fi
    local suite=""
    if [ "$repo_mode" = "backports" ]; then
      if [ "$OS_FAMILY" = "debian" ]; then
        suite=$(podman_backports_suite)
        if [ -z "$suite" ]; then
          log_warn "No *-backports APT repository found; installing Podman from the normal repositories"
        fi
      else
        log_warn "Podman backports only exist for Debian; using the distro packages"
      fi
    fi
    if [ -n "$suite" ]; then
      run_cmd "Install Podman from ${suite}" env DEBIAN_FRONTEND=noninteractive apt-get install -y -t "$suite" "${podman_pkgs[@]}" || return 1
    else
      pm_install "${podman_pkgs[@]}" || return 1
    fi
    pkg_install_optional passt
  fi
  if ! have podman; then
    log_error "Podman installation did not produce a podman binary"
    return 1
  fi
  log_ok "Podman installed ($(podman --version 2>/dev/null || true))"
  return 0
}

compose_resolve_tag() {
  local want_version="${TEMPER_COMPOSE_VERSION:-latest}"
  local resolved_tag=""
  if [ "$want_version" = "latest" ] || [ -z "$want_version" ]; then
    resolved_tag=$(resolve_latest_tag "docker/compose") || return 1
  else
    resolved_tag="$want_version"
    if [[ "$resolved_tag" != v* ]]; then
      resolved_tag="v${resolved_tag}"
    fi
  fi
  [[ "$resolved_tag" =~ ^v[0-9][A-Za-z0-9._-]*$ ]] || return 1
  printf '%s' "$resolved_tag"
}

# True when <binary> is the official Go-based Docker Compose (major version >= 2).
compose_binary_is_official() {
  local bin="$1"
  local out=""
  if [ -z "$bin" ] || [ ! -x "$bin" ]; then
    return 1
  fi
  out=$("$bin" version 2>&1 || true)
  if [[ "$out" =~ Docker\ Compose\ version\ v?([0-9]+)\.[0-9]+ ]]; then
    [ "${BASH_REMATCH[1]}" -ge 2 ]
    return
  fi
  return 1
}

compose_detect_effective() {
  local bin=""
  COMPOSE_BIN_EFFECTIVE=""
  for bin in /usr/local/bin/docker-compose /usr/bin/docker-compose; do
    if [ -x "$bin" ]; then
      COMPOSE_BIN_EFFECTIVE="$bin"
      return 0
    fi
  done
  if have docker-compose; then
    COMPOSE_BIN_EFFECTIVE=$(command -v docker-compose)
    return 0
  fi
  return 1
}

compose_ensure_cli_plugin() {
  local src="$1"
  [ -n "$src" ] || return 0
  mkdir -p /usr/libexec/docker/cli-plugins
  # Always refresh the link so an upgrade never leaves a stale plugin binary.
  ln -sfn "$src" /usr/libexec/docker/cli-plugins/docker-compose
}

compose_install_binary() {
  if is_dry_run; then
    log_info "[dry-run] would use a native official Docker Compose when available, otherwise download and verify the official release binary from github.com/docker/compose/releases and install it to ${DOCKER_COMPOSE_BIN} and /usr/libexec/docker/cli-plugins/docker-compose"
    COMPOSE_BIN_EFFECTIVE="$DOCKER_COMPOSE_BIN"
    return 0
  fi

  case "${TEMPER_COMPOSE_SOURCE,,}" in
    github)
      if have docker-compose; then
        log_info "TEMPER_COMPOSE_SOURCE=github: installing the latest official Docker Compose binary (native: $(docker-compose version 2>/dev/null | head -n 1 || true))"
      fi
      ;;
    distro)
      if [ "$OS_ID" = "fedora" ] && ! have docker-compose; then
        pkg_install_optional docker-compose
      fi
      if [ "$OS_FAMILY" = "debian" ] && ! have docker-compose; then
        pkg_install_optional docker-compose-v2
      fi
      if compose_detect_effective && compose_binary_is_official "$COMPOSE_BIN_EFFECTIVE"; then
        log_ok "Using distro official Docker Compose (${COMPOSE_BIN_EFFECTIVE}): $("$COMPOSE_BIN_EFFECTIVE" version 2>/dev/null | head -n 1 || true)"
        compose_ensure_cli_plugin "$COMPOSE_BIN_EFFECTIVE"
        return 0
      fi
      log_warn "No official Docker Compose found in the distro repositories; using the verified GitHub release instead"
      ;;
    *)
      log_error "Invalid TEMPER_COMPOSE_SOURCE '${TEMPER_COMPOSE_SOURCE}' (github | distro)"
      return 1
      ;;
  esac
  ensure_download_tools || return 1

  local arch_name=""
  case "$ARCH" in
    amd64) arch_name="x86_64" ;;
    arm64) arch_name="aarch64" ;;
    *)
      log_error "Unsupported architecture for Docker Compose binary: ${ARCH}"
      return 1
      ;;
  esac
  local tag=""
  if ! tag=$(compose_resolve_tag); then
    log_error "Could not resolve Docker Compose release tag (TEMPER_COMPOSE_VERSION='${TEMPER_COMPOSE_VERSION}')"
    return 1
  fi
  local version="${tag#v}"
  if [ -x "$DOCKER_COMPOSE_BIN" ] && compose_binary_is_official "$DOCKER_COMPOSE_BIN" &&
    "$DOCKER_COMPOSE_BIN" version 2>/dev/null | grep -Fq "$version"; then
    log_ok "Official Docker Compose ${tag} is already installed at ${DOCKER_COMPOSE_BIN}"
    COMPOSE_BIN_EFFECTIVE="$DOCKER_COMPOSE_BIN"
    compose_ensure_cli_plugin "$DOCKER_COMPOSE_BIN"
    return 0
  fi

  local asset="docker-compose-linux-${arch_name}"
  local base="https://github.com/docker/compose/releases/download/${tag}/${asset}"
  local tmpdir binary checksum_file expected actual
  tmpdir=$(mktemp -d "${TEMPER_TMPDIR}/compose.XXXXXX")
  binary="${tmpdir}/${asset}"
  checksum_file="${tmpdir}/${asset}.sha256"

  if ! download_file "$base" "$binary"; then
    rm -rf "$tmpdir"
    return 1
  fi
  if ! download_file "${base}.sha256" "$checksum_file"; then
    log_error "Official checksum file is unavailable for ${asset} (${tag}); refusing unverified install"
    rm -rf "$tmpdir"
    return 1
  fi
  expected=$(awk 'NR == 1 { print $1 }' "$checksum_file")
  if [[ ! "$expected" =~ ^[0-9a-fA-F]{64}$ ]]; then
    log_error "Could not parse SHA-256 checksum for ${asset}"
    rm -rf "$tmpdir"
    return 1
  fi
  actual=$(sha256sum "$binary" | awk '{ print $1 }')
  if [ "${expected,,}" != "${actual,,}" ]; then
    log_error "Checksum mismatch for ${asset} (expected ${expected}, got ${actual})"
    rm -rf "$tmpdir"
    return 1
  fi
  log_ok "Verified Docker Compose ${tag} SHA-256 checksum"
  mkdir -p "$(dirname "$DOCKER_COMPOSE_BIN")" /usr/libexec/docker/cli-plugins
  install -m 0755 "$binary" "$DOCKER_COMPOSE_BIN"
  selinux_relabel_path "$DOCKER_COMPOSE_BIN"
  compose_ensure_cli_plugin "$DOCKER_COMPOSE_BIN"
  rm -rf "$tmpdir"
  COMPOSE_BIN_EFFECTIVE="$DOCKER_COMPOSE_BIN"
  if "$DOCKER_COMPOSE_BIN" version >/dev/null 2>&1; then
    log_ok "Installed official Docker Compose ${tag} to ${DOCKER_COMPOSE_BIN} and /usr/libexec/docker/cli-plugins/docker-compose"
  else
    log_warn "docker-compose binary was installed but 'docker-compose version' failed"
  fi
  return 0
}

# TOML array of compose providers for /etc/containers/containers.conf:
# the effective verified binary first, then the standard locations (deduped).
podman_compose_providers_toml() {
  local -a paths=()
  local candidate existing known
  for candidate in "$COMPOSE_BIN_EFFECTIVE" /usr/local/bin/docker-compose /usr/bin/docker-compose; do
    [ -n "$candidate" ] || continue
    existing=0
    for known in "${paths[@]}"; do
      if [ "$known" = "$candidate" ]; then
        existing=1
      fi
    done
    if [ "$existing" -eq 0 ]; then
      paths+=("$candidate")
    fi
  done
  local out="[" i
  for i in "${!paths[@]}"; do
    if [ "$i" -gt 0 ]; then
      out+=", "
    fi
    out+="\"${paths[$i]}\""
  done
  out+="]"
  printf '%s' "$out"
}

podman_configure_socket_and_user() {
  local linger_user="${ADMIN_USER_EFFECTIVE:-${TEMPER_ADMIN_USER:-}}"
  if is_dry_run; then
    log_info "[dry-run] would enable podman.socket (system), configure linger and user podman.socket for ${linger_user:-<no admin user>}, and create docker.sock compatibility"
    return 0
  fi
  if is_systemd; then
    if systemctl list-unit-files --no-legend podman.socket 2>/dev/null | grep -q '^podman\.socket'; then
      run_cmd "Enable and start podman.socket (system)" systemctl enable --now podman.socket || log_warn "Could not enable podman.socket"
    else
      log_warn "podman.socket unit not found; skipping system-wide socket"
    fi
  else
    log_warn "systemd is not running; podman.socket not enabled"
  fi

  if is_true "$TEMPER_PODMAN_LINGER" && [ -n "$linger_user" ] && user_exists "$linger_user"; then
    if have loginctl; then
      run_cmd "Enable linger for ${linger_user}" loginctl enable-linger "$linger_user" || log_warn "Could not enable linger for ${linger_user}"
    fi
    local uid="" attempt=1 user_socket_ok=0
    uid=$(id -u "$linger_user" 2>/dev/null || true)
    if [ -n "$uid" ] && is_systemd; then
      while [ "$attempt" -le 3 ]; do
        if run_cmd "Enable user-level podman.socket for ${linger_user}" \
          runuser -u "$linger_user" -- env XDG_RUNTIME_DIR="/run/user/${uid}" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/${uid}/bus" \
          systemctl --user enable --now podman.socket; then
          user_socket_ok=1
          break
        fi
        sleep 1
        attempt=$((attempt + 1))
      done
      if [ "$user_socket_ok" -ne 1 ]; then
        log_warn "Could not enable user-level podman.socket for ${linger_user}; it will be enabled at next login"
      fi
    fi
  elif is_true "$TEMPER_PODMAN_LINGER"; then
    log_debug "No admin user available for rootless linger setup"
  fi

  if is_true "$TEMPER_PODMAN_DOCKER_SOCKET"; then
    if [ -e /var/run/docker.sock ] && [ ! -L /var/run/docker.sock ]; then
      log_warn "Existing non-symlink /var/run/docker.sock found; refusing to replace it"
    else
      write_config_file "/etc/tmpfiles.d/temper-podman-docker.conf" 0644 <<'EOF'
# Managed by temper - keep the Docker socket compatibility link after reboot
L+ /run/docker.sock - - - - /run/podman/podman.sock
EOF
      if have systemd-tmpfiles; then
        run_cmd "Create /run/docker.sock compatibility link" systemd-tmpfiles --create /etc/tmpfiles.d/temper-podman-docker.conf ||
          log_warn "Could not create /run/docker.sock now; it will be created at boot"
      fi
    fi
    write_config_file "/etc/profile.d/99-temper-podman-docker.sh" 0644 <<'EOF'
# Managed by temper - point Docker-compatible CLI tools at the right Podman socket
if [ "$(id -u)" -eq 0 ]; then
    if [ -S /run/podman/podman.sock ]; then
        export DOCKER_HOST="unix:///run/podman/podman.sock"
    fi
elif [ -S "/run/user/$(id -u)/podman/podman.sock" ]; then
    export DOCKER_HOST="unix:///run/user/$(id -u)/podman/podman.sock"
fi
EOF
  fi
  return 0
}

podman_install_docker_compat() {
  if ! is_true "$TEMPER_PODMAN_DOCKER_SOCKET"; then
    return 0
  fi
  if [ "$OS_FAMILY" = "debian" ]; then
    # --no-install-recommends keeps Debian's old python docker-compose out.
    if ! pkg_is_installed podman-docker; then
      pm_install_no_recommends podman-docker || log_warn "Could not install podman-docker (optional)"
    fi
  else
    pkg_install_optional podman-docker
  fi
  # The marker file tells the docker CLI shim not to print the emulation warning.
  write_config_file "/etc/containers/nodocker" 0644 </dev/null
  return 0
}

# Actually run `podman compose -v` and report what it does.
podman_compose_verify() {
  if ! have podman; then
    return 0
  fi
  local pver="" out="" docker_out="" docker_note=""
  pver=$(podman --version 2>/dev/null | head -n 1)
  if have timeout; then
    out=$(timeout 20 podman compose -v 2>&1 || true)
  else
    out=$(podman compose -v 2>&1 || true)
  fi
  if printf '%s' "$out" | grep -q 'Docker Compose version'; then
    out=$(printf '%s\n' "$out" | grep -m1 'Docker Compose version')
    if have docker; then
      if have timeout; then
        docker_out=$(timeout 20 docker compose -v 2>&1 || true)
      else
        docker_out=$(docker compose -v 2>&1 || true)
      fi
      docker_out=$(printf '%s\n' "$docker_out" | grep -m1 'Docker Compose version' || true)
      if [ -n "$docker_out" ]; then
        docker_note=" | docker compose -v: ${docker_out}"
      fi
    fi
    log_ok "podman compose -v: ${out} (${pver})${docker_note}"
    return 0
  fi
  log_warn "podman compose is not usable here: $(printf '%s' "$out" | head -n 1)"
  log_warn "podman compose needs Podman 4.7+ (installed: ${pver}). ${COMPOSE_BIN_EFFECTIVE:-docker-compose} still works directly against the Podman socket, for example: DOCKER_HOST=unix:///run/podman/podman.sock docker-compose version"
  return 0
}

podman_configure() {
  podman_install_packages || return 1
  podman_install_docker_compat || return 1
  compose_install_binary || return 1
  local providers=""
  providers=$(podman_compose_providers_toml)
  if is_dry_run; then
    log_info "[dry-run] would set [engine] compose_providers=${providers} and compose_warning_logs=false in /etc/containers/containers.conf, set unqualified-search-registries=[\"docker.io\"] in /etc/containers/registries.conf"
    podman_configure_socket_and_user
    return 0
  fi
  toml_engine_set "/etc/containers/containers.conf" \
    "compose_providers=${providers}" \
    "compose_warning_logs=false"
  toml_top_set "/etc/containers/registries.conf" "unqualified-search-registries" "[\"docker.io\"]"
  log_ok "Configured Podman compose providers (${providers}) and registries.conf"
  podman_configure_socket_and_user || log_warn "Some Podman socket/linger options failed; review the warnings above"
  podman_compose_verify || true
  return 0
}

# --- TUI configuration ------------------------------------------------------
module_containers_configure() {
  local choice="" val="" backports_suite=""
  local -a rows=()
  while true; do
    rows=("runtime" "Runtime .............. [${TEMPER_CONTAINER_RUNTIME}]")
    case "${TEMPER_CONTAINER_RUNTIME,,}" in
      docker)
        rows+=("docker_repo" "Docker source ........ [${TEMPER_DOCKER_REPO}]")
        rows+=("docker_group" "Add admin to docker grp [$(tui_state "$TEMPER_DOCKER_GROUP")]")
        ;;
      podman)
        rows+=("podman_repo" "Podman source ........ [${TEMPER_PODMAN_REPO}]")
        rows+=("compose_source" "Compose source ....... [${TEMPER_COMPOSE_SOURCE}]")
        rows+=("podman_linger" "Rootless podman.socket [$(tui_state "$TEMPER_PODMAN_LINGER")]")
        rows+=("podman_socket" "Docker socket compat . [$(tui_state "$TEMPER_PODMAN_DOCKER_SOCKET")]")
        ;;
    esac
    if ! choice=$(tui_hub "Container settings" "Step ${STEP_INDEX}/${STEP_TOTAL} - pick a row to edit, or continue." "${rows[@]}"); then
      return 1
    fi
    case "$choice" in
      done) return 0 ;;
      runtime)
        if ! val=$(tui_menu "Container runtime" "Choose the container runtime to install:

- none   - do not install or configure containers (safest if unused)
- docker - Docker CE from the official Docker repository
- podman - Podman with the official Docker Compose (no podman-compose)" \
          "none" "none: skip container runtime installation" \
          "docker" "docker: Docker CE (official repo, Compose plugin)" \
          "podman" "podman: Podman + official Docker Compose"); then
          return 1
        fi
        TEMPER_CONTAINER_RUNTIME="$val"
        ;;
      docker_repo)
        if ! val=$(tui_menu "Docker package source" "Where should Docker come from?

- official: Docker's own repository (latest Docker CE + Compose plugin) - recommended
- distro:   your distro packages (docker.io + compose on Debian, native docker on RedHat)" \
          "official" "official: download.docker.com (latest, recommended)" \
          "distro" "distro: native distribution packages"); then
          return 1
        fi
        TEMPER_DOCKER_REPO="$val"
        ;;
      docker_group)
        if ! tui_ask_bool TEMPER_DOCKER_GROUP "Docker group" \
          "Add the admin user (${TEMPER_ADMIN_USER:-<none>}) to the docker group?

Note: docker group membership is effectively root-equivalent on the host." \
          "$(tui_def_bool "$TEMPER_DOCKER_GROUP")"; then
          return 1
        fi
        ;;
      podman_repo)
        backports_suite=$(podman_backports_suite)
        if [ -n "$backports_suite" ]; then
          if ! val=$(tui_menu "Podman package source" "Podman comes from the distribution repositories. There is no official third-party Podman repository for Debian (Kubic is deprecated); Debian 13, Ubuntu 24.04+, RHEL 9+ and Fedora ship it natively.

A backports repository was found on this system: ${backports_suite}" \
            "distro" "distro: native repositories (recommended)" \
            "backports" "backports: newer Podman from ${backports_suite}"); then
            return 1
          fi
          TEMPER_PODMAN_REPO="$val"
        else
          TEMPER_PODMAN_REPO="distro"
          tui_msgbox "Podman package source" "Podman installs from the distribution repositories.

There is no official third-party Podman repository for Debian (Kubic is deprecated). Debian 13, Ubuntu 24.04+, RHEL 9+ and Fedora ship Podman natively. No *-backports repository was found here, so backports are not offered."
        fi
        ;;
      compose_source)
        if ! val=$(tui_menu "Docker Compose source" "Which official Docker Compose should Podman use?

- github: latest official binary from github.com/docker/compose, SHA-256 verified - recommended
- distro: the package from your distro (may be older)" \
          "github" "github: latest official binary, checksum verified (recommended)" \
          "distro" "distro: distribution package (may be older)"); then
          return 1
        fi
        TEMPER_COMPOSE_SOURCE="$val"
        ;;
      podman_linger)
        if ! tui_ask_bool TEMPER_PODMAN_LINGER "Rootless podman.socket" \
          "Enable linger and the user-level podman.socket for the admin user (${TEMPER_ADMIN_USER:-<none>})?" \
          "$(tui_def_bool "$TEMPER_PODMAN_LINGER")"; then
          return 1
        fi
        ;;
      podman_socket)
        if ! tui_ask_bool TEMPER_PODMAN_DOCKER_SOCKET "Docker socket compatibility" \
          "Install podman-docker, keep /run/docker.sock -> /run/podman/podman.sock after reboot (tmpfiles.d)
and export the right DOCKER_HOST per user in /etc/profile.d/?

Lets docker-compose and Docker-compatible tools talk to Podman." \
          "$(tui_def_bool "$TEMPER_PODMAN_DOCKER_SOCKET")"; then
          return 1
        fi
        ;;
    esac
  done
}

module_containers_summary() {
  local rt="${TEMPER_CONTAINER_RUNTIME,,}"
  printf '  Runtime: %s\n' "$rt"
  case "$rt" in
    docker)
      printf '  Docker source: %s | log rotation json-file max-size=%s max-file=%s\n' \
        "$TEMPER_DOCKER_REPO" "$TEMPER_DOCKER_LOG_MAX_SIZE" "$TEMPER_DOCKER_LOG_MAX_FILE"
      printf '  live-restore=%s userland-proxy=%s add admin to docker group=%s\n' \
        "$TEMPER_DOCKER_LIVE_RESTORE" "$TEMPER_DOCKER_USERLAND_PROXY" "$(tui_state "$TEMPER_DOCKER_GROUP")"
      ;;
    podman)
      printf '  Podman + official Docker Compose (%s), never podman-compose\n' "$TEMPER_COMPOSE_VERSION"
      printf '  podman source: %s | compose source: %s\n' "$TEMPER_PODMAN_REPO" "$TEMPER_COMPOSE_SOURCE"
      printf '  compose provider: %s | unqualified registries: docker.io\n' "${COMPOSE_BIN_EFFECTIVE:-$DOCKER_COMPOSE_BIN}"
      printf '  rootless linger: %s | docker.sock compatibility: %s\n' \
        "$(tui_state "$TEMPER_PODMAN_LINGER")" "$(tui_state "$TEMPER_PODMAN_DOCKER_SOCKET")"
      ;;
    *) printf '  No container runtime will be installed\n' ;;
  esac
}

# --- Module entry point -----------------------------------------------------
module_containers_run() {
  containers_validate_runtime || return 1
  case "${TEMPER_CONTAINER_RUNTIME,,}" in
    none)
      log_info "Container runtime 'none' - skipping container installation"
      return 0
      ;;
    docker)
      docker_configure
      return $?
      ;;
    podman)
      podman_configure
      return $?
      ;;
  esac
  return 0
}
