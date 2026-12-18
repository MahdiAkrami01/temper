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
