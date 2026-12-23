#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Run cargo tests with live host commands trapped on PATH. Tests that invoke a
# system tool fail the run and record the command instead of mutating the host.
set -eu

# Compile with the real PATH so toolchain discovery is never shadowed.
cargo test --locked --no-run

tmpdir="$(mktemp -d "${TMPDIR:-/tmp}/temper-test-trap.XXXXXX")"
trap 'rm -rf "$tmpdir"' EXIT HUP INT TERM

trap_dir="$tmpdir/bin"
trap_log="$tmpdir/violations.log"
mkdir -p "$trap_dir"
: > "$trap_log"

trap_commands="
dnf dnf5 rpm apt apt-get apt-cache apt-mark dpkg dpkg-query needs-restarting
firewall-cmd ufw iptables nft ip ss resolvectl wg wg-quick certbot systemctl
journalctl loginctl timedatectl hostnamectl localectl tuned-adm modprobe sysctl
swapon swapoff mount umount lsblk smartctl lvs du df chronyc systemd-detect-virt
docker podman docker-compose fail2ban-client sshd ssh-keygen passwd chpasswd
useradd usermod userdel visudo semanage getenforce setenforce restorecon
aa-status aa-enforce aa-complain aa-disable audit2why ausearch
"

for cmd in $trap_commands; do
    cat > "$trap_dir/$cmd" <<'EOF'
#!/bin/sh
cmd=$(basename "$0")
printf '%s %s\n' "$cmd" "$*" >> "$TRAP_LOG"
echo "temper test-safe: blocked live command: $cmd $*" >&2
exit 97
EOF
    chmod 0755 "$trap_dir/$cmd"
done

set +e
PATH="$trap_dir:$PATH" TRAP_LOG="$trap_log" cargo test --locked -- --test-threads=4 "$@"
status=$?
set -e

if [ -s "$trap_log" ]; then
    echo "temper test-safe: tests invoked live host commands:" >&2
    sort -u "$trap_log" >&2
    exit 1
fi

exit "$status"
