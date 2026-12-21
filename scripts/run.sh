#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# temper launcher - fetch and run the latest static musl binary.
set -eu
repo="${TEMPER_REPO:-MahdiAkrami01/temper}"
tag="${TEMPER_RELEASE_TAG:-latest}"
case "$(uname -s):$(uname -m)" in
  Linux:x86_64 | Linux:amd64) asset="temper-linux-amd64" ;;
  Linux:aarch64 | Linux:arm64) asset="temper-linux-arm64" ;;
  *) printf 'temper: unsupported platform %s %s\n' "$(uname -s)" "$(uname -m)" >&2; exit 1 ;;
esac
tmpdir="$(mktemp -d "${TMPDIR:-/tmp}/temper.XXXXXX")"
trap 'rm -rf "$tmpdir"' EXIT HUP INT TERM
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --connect-timeout 15 -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q --tries=3 --timeout=15 -O "$2" "$1"
  else
    printf 'temper: curl or wget is required\n' >&2; exit 1
  fi
}
fetch_stdout() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --connect-timeout 15 "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q --tries=3 --timeout=15 -O - "$1"
  else
    printf 'temper: curl or wget is required\n' >&2; exit 1
  fi
}
if [ "$tag" = "latest" ]; then
  prerelease="${TEMPER_PRERELEASE:-0}"
  case "${TEMPER_CHANNEL:-}" in
    beta | pre | prerelease) prerelease=1 ;;
  esac
  case "$prerelease" in
    1 | true | yes | on) prerelease=1 ;;
    *) prerelease=0 ;;
  esac
  probe=""
  if [ "$prerelease" != "1" ]; then
    if command -v curl >/dev/null 2>&1; then
      probe="$(curl -sSL -o /dev/null -w '%{url_effective}' --retry 3 --connect-timeout 15 "https://github.com/$repo/releases/latest" 2>/dev/null || true)"
      probe="${probe##*/}"
    elif command -v wget >/dev/null 2>&1; then
      probe="$(wget -q -S --spider "https://github.com/$repo/releases/latest" 2>&1 | sed -n 's/.*[Ll]ocation:[[:space:]]*//p' | tail -n 1 | tr -d '\r' | sed 's#.*/##' || true)"
    fi
    case "$probe" in
      "" | latest | releases | download) probe="" ;;
    esac
  fi
  # releases.atom is served from github.com (no 60 req/h API limit) and is
  # newest-first including pre-releases.
  if [ -z "$probe" ]; then
    atom="$(fetch_stdout "https://github.com/$repo/releases.atom" 2>/dev/null || true)"
    probe="$(printf '%s\n' "$atom" | sed -n 's#.*/releases/tag/\([^"]*\)".*#\1#p' | head -n 1)"
  fi
  if [ -z "$probe" ]; then
    api="https://api.github.com/repos/$repo/releases?per_page=1"
    body=""
    if command -v curl >/dev/null 2>&1; then
      if [ -n "${GITHUB_TOKEN:-}" ]; then
        body="$(curl -fsSL -H 'Accept: application/vnd.github+json' -H 'User-Agent: temper' -H "Authorization: Bearer $GITHUB_TOKEN" "$api" 2>/dev/null || true)"
      else
        body="$(curl -fsSL -H 'Accept: application/vnd.github+json' -H 'User-Agent: temper' "$api" 2>/dev/null || true)"
      fi
    elif command -v wget >/dev/null 2>&1; then
      if [ -n "${GITHUB_TOKEN:-}" ]; then
        body="$(wget -q --header='Accept: application/vnd.github+json' --header='User-Agent: temper' --header="Authorization: Bearer $GITHUB_TOKEN" -O - "$api" 2>/dev/null || true)"
      else
        body="$(wget -q --header='Accept: application/vnd.github+json' --header='User-Agent: temper' -O - "$api" 2>/dev/null || true)"
      fi
    fi
    probe="$(printf '%s\n' "$body" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  fi
  if [ -z "$probe" ]; then
    printf 'temper: could not resolve the latest release tag for %s (set TEMPER_RELEASE_TAG=vX.Y.Z)\n' "$repo" >&2
    exit 1
  fi
  tag="$probe"
fi
case "$tag" in latest) base="https://github.com/$repo/releases/latest/download" ;; *) base="https://github.com/$repo/releases/download/$tag" ;; esac
fetch "$base/$asset" "$tmpdir/$asset"
fetch "$base/SHA256SUMS" "$tmpdir/SHA256SUMS"
expected="$(awk -v a="$asset" '$2 == a { print $1; exit }' "$tmpdir/SHA256SUMS")"
if [ -z "$expected" ]; then
  printf 'temper: no checksum for %s\n' "$asset" >&2; exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmpdir/$asset" | awk '{ print $1 }')"
elif command -v openssl >/dev/null 2>&1; then
  actual="$(openssl dgst -sha256 "$tmpdir/$asset" | awk '{ print $NF }')"
else
  printf 'temper: sha256sum or openssl is required\n' >&2; exit 1
fi
if [ "$expected" != "$actual" ]; then
  printf 'temper: checksum mismatch for %s\n' "$asset" >&2; exit 1
fi
mv "$tmpdir/$asset" "$tmpdir/temper"
chmod 0755 "$tmpdir/temper"
# RHEL-family sudo secure_path excludes /usr/local/bin: keep a safe bridge so
# `sudo temper` resolves. Never overwrite a regular file at /usr/bin/temper.
install_path=/usr/local/bin/temper
usr_bin_link=/usr/bin/temper
if [ -e "$install_path" ]; then
  if [ ! -e "$usr_bin_link" ] && [ ! -L "$usr_bin_link" ]; then
    ln -sf "$install_path" "$usr_bin_link" 2>/dev/null || true
  elif [ -L "$usr_bin_link" ] && [ "$(readlink "$usr_bin_link")" = "$install_path" ]; then
    ln -sf "$install_path" "$usr_bin_link" 2>/dev/null || true
  fi
fi
if [ -t 0 ]; then
  "$tmpdir/temper" "$@"
elif (: </dev/tty) 2>/dev/null; then
  "$tmpdir/temper" "$@" </dev/tty
else
  "$tmpdir/temper" "$@"
fi
