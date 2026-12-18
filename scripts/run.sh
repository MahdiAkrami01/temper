#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# temper launcher - fetch and run the latest static musl binary.
set -eu

repo="${TEMPER_REPO:-MahdiAkrami01/temper}"
tag="${TEMPER_RELEASE_TAG:-latest}"
if [ "$tag" = "latest" ]; then
  base="https://github.com/$repo/releases/latest/download"
else
  base="https://github.com/$repo/releases/download/$tag"
fi

case "$(uname -s):$(uname -m)" in
  Linux:x86_64 | Linux:amd64) asset="temper-linux-amd64" ;;
  Linux:aarch64 | Linux:arm64) asset="temper-linux-arm64" ;;
  *)
    printf 'temper: unsupported platform %s %s\n' "$(uname -s)" "$(uname -m)" >&2
    exit 1
    ;;
esac

tmpdir="$(mktemp -d "${TMPDIR:-/tmp}/temper.XXXXXX")"
trap 'rm -rf "$tmpdir"' EXIT HUP INT TERM
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --connect-timeout 15 -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q --tries=3 --timeout=15 -O "$2" "$1"
  else
    printf 'temper: curl or wget is required\n' >&2
    exit 1
  fi
}
fetch "$base/$asset" "$tmpdir/$asset"
fetch "$base/SHA256SUMS" "$tmpdir/SHA256SUMS"
grep "  $asset\$" "$tmpdir/SHA256SUMS" >"$tmpdir/$asset.sha256"
(cd "$tmpdir" && sha256sum -c "$asset.sha256")
mv "$tmpdir/$asset" "$tmpdir/temper"
chmod 0755 "$tmpdir/temper"

if [ -t 0 ]; then
  "$tmpdir/temper" "$@"
elif (: </dev/tty) 2>/dev/null; then
  "$tmpdir/temper" "$@" </dev/tty
else
  "$tmpdir/temper" "$@"
fi
