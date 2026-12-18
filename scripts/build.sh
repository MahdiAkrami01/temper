#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# build.sh — bundle src/* into a single self-contained executable dist/temper.sh
#
# Usage: scripts/build.sh [version]
#   version defaults to $VERSION, then `git describe`, then "0.0.0-dev".

set -euo pipefail

ROOT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DIST_DIR="${ROOT_DIR}/dist"
OUT_FILE="${DIST_DIR}/temper.sh"

resolve_version() {
  local v="${1:-${VERSION:-}}"
  if [ -z "$v" ] && command -v git >/dev/null 2>&1; then
    v=$(git -C "$ROOT_DIR" describe --tags --always --dirty 2>/dev/null || true)
  fi
  if [ -z "$v" ]; then
    v="0.0.0-dev"
  fi
  if [[ ! "$v" =~ ^[A-Za-z0-9._+-]+$ ]]; then
    printf 'build.sh: invalid version string: %s\n' "$v" >&2
    exit 1
  fi
  printf '%s' "$v"
}

main() {
  local version
  version=$(resolve_version "${1:-}")

  local header="${ROOT_DIR}/src/00-header.sh"
  if [ ! -f "$header" ]; then
    printf 'build.sh: missing %s\n' "$header" >&2
    exit 1
  fi

  local -a files=(
    "${ROOT_DIR}/src/01-defaults.sh"
    "${ROOT_DIR}/src/02-core.sh"
    "${ROOT_DIR}/src/03-tui.sh"
    "${ROOT_DIR}/src/modules/10-proxy.sh"
    "${ROOT_DIR}/src/modules/20-system.sh"
    "${ROOT_DIR}/src/modules/30-packages.sh"
    "${ROOT_DIR}/src/modules/40-memory.sh"
    "${ROOT_DIR}/src/modules/50-tuned.sh"
    "${ROOT_DIR}/src/modules/60-systemd.sh"
    "${ROOT_DIR}/src/modules/70-ssh-user.sh"
    "${ROOT_DIR}/src/modules/80-security.sh"
    "${ROOT_DIR}/src/modules/90-containers.sh"
    "${ROOT_DIR}/src/99-main.sh"
  )

  local f
  for f in "${files[@]}"; do
    if [ ! -f "$f" ]; then
      printf 'build.sh: missing source file %s\n' "$f" >&2
      exit 1
    fi
  done

  mkdir -p "$DIST_DIR"
  local tmp
  tmp=$(mktemp "${TMPDIR:-/tmp}/temper-build.XXXXXX")
  trap 'rm -f "${tmp:-}"' EXIT

  {
    sed "s/__TEMPER_VERSION__/${version}/g" "$header"
    printf '\n'
    for f in "${files[@]}"; do
      # Strip only a leading shebang from each fragment; preserve shebangs that
      # live inside generated heredocs (e.g. helper scripts written to disk).
      awk 'NR == 1 && /^#!/ { next } { print }' "$f"
      printf '\n'
    done
  } >"$tmp"

  if grep -q '__TEMPER_VERSION__' "$tmp"; then
    printf 'build.sh: version placeholder was not replaced\n' >&2
    exit 1
  fi

  if ! bash -n "$tmp"; then
    printf 'build.sh: syntax check failed for the bundled script\n' >&2
    exit 1
  fi

  chmod 0755 "$tmp"
  mv -f "$tmp" "$OUT_FILE"
  trap - EXIT

  local sha
  sha=$(sha256sum "$OUT_FILE" | awk '{ print $1 }')
  printf 'Built %s\n' "$OUT_FILE"
  printf 'Version: %s\n' "$version"
  printf 'SHA256:  %s\n' "$sha"
}

main "$@"
