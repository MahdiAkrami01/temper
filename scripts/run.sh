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
  probe=""
  if command -v curl >/dev/null 2>&1; then
    probe="$(curl -sSL -o /dev/null -w '%{url_effective}' --retry 3 --connect-timeout 15 "https://github.com/$repo/releases/latest" 2>/dev/null || true)"
    probe="${probe##*/}"
  elif command -v wget >/dev/null 2>&1; then
    probe="$(wget -q -S --spider "https://github.com/$repo/releases/latest" 2>&1 | sed -n 's/.*[Ll]ocation:[[:space:]]*//p' | tail -n 1 | tr -d '\r' | sed 's#.*/##' || true)"
  fi
  case "$probe" in
    "" | latest | releases | download) probe="" ;;
  esac
  if [ -z "$probe" ]; then
    body="$(fetch_stdout "https://api.github.com/repos/$repo/releases?per_page=1" || true)"
    probe="$(printf '%s\n' "$body" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  fi
  if [ -z "$probe" ]; then
    printf 'temper: could not resolve the latest release tag for %s\n' "$repo" >&2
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
if [ -t 0 ]; then
  "$tmpdir/temper" "$@"
elif (: </dev/tty) 2>/dev/null; then
  "$tmpdir/temper" "$@" </dev/tty
else
  "$tmpdir/temper" "$@"
fi
