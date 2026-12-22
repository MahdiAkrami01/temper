#!/usr/bin/env python3
"""Unit tests for the screenshot sanitizer (render_shots.py).

The tests build synthetic dashboard/setup captures that mimic the CI
ubuntu-latest and Fedora/RHEL hosts, so the sanitizer is verified without a
live TUI, Pillow, or the Iosevka font.
"""
import os
import re
import sys
import types
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)

# render_shots imports Renderer from render.py; render.py needs Pillow and the
# Iosevka font at import time. Stub it so these sanitizer tests are pure-python.
if "render" not in sys.modules:
    stub = types.ModuleType("render")
    stub.Renderer = object
    sys.modules["render"] = stub

import render_shots as rs  # noqa: E402

W = rs.W
ROWS = rs.ROWS
FG = rs.FG
BG = (0x0f, 0x17, 0x2a)


def to_rows(lines):
    out = []
    for line in lines:
        cells = [(ch, FG, BG, False) for ch in line[:W]]
        cells += [(" ", FG, BG, False)] * (W - len(cells))
        out.append(cells)
    while len(out) < ROWS:
        out.append([(" ", FG, BG, False)] * W)
    return out[:ROWS]


def blank_lines():
    return [" " * W for _ in range(ROWS)]


def write(lines, y, x, text):
    line = lines[y]
    lines[y] = line[:x] + text[: W - x] + line[x + len(text):]


def box_top(title, width):
    inner = width - 2
    body = f" {title} "
    return "┌" + (body + "─" * max(0, inner - len(body)))[:inner] + "┐"


def box_bottom(width):
    return "└" + "─" * (width - 2) + "┘"


def card_row(width, content):
    inner = width - 2
    return "│" + content[:inner].ljust(inner) + "│"


def telemetry_line(v):
    pieces = [
        f" CPU [█···] {v['cpu_pct']}%",
        f" RAM [██···] {v['ram_short']} {v['ram_pct']}%",
        f" Disk [████·] {v['disk_short']} {v['disk_pct']}%",
        f" Load {v['load0']}",
        f" ↓1 ↑1 {v['os_host']}",
    ]
    widths = [17, 29, 29, 11, 33]
    segs = [p[:w].ljust(w) for p, w in zip(pieces, widths)]
    line = "│" + "│".join(segs) + "│"
    assert len(line) == W, len(line)
    return line


V_UBUNTU = {
    "os_line1": "Ubuntu 24.04.3 LTS (noble)",
    "os_line2": "(debian, apt)",
    "kernel": "6.8.0-1018-azure",
    "arch": "x86_64",
    "cpu_line1": "AMD EPYC",
    "cpu_line2": "9B14 96-Core Processor",
    "virt": "kvm",
    "hostname": "fv-az999-12",
    "uptime": "0d 0h 4m",
    "load_avg": "1.23 / 0.98 / 0.71",
    "tz": "Etc/UTC",
    "ram": "1.9 GiB / 15.6 GiB",
    "swap": "--",
    "disk": "44.5 GiB / 72.4 GiB",
    "ram_short": "820M/15.6G",
    "disk_short": "44.5/72.4G",
    "cpu_pct": "44",
    "ram_pct": "5",
    "disk_pct": "62",
    "load0": "1.23",
    "os_host": "Ubuntu 24.04 • fv-az999-12",
    "firewall": "INACTIVE (ufw)",
    "ssh": "port 22 │ password │ root: yes",
    "fail2ban": "inactive",
    "mac_label": "AppArmor",
    "mac": "active (2 enforced)",
    "services": "3 failed",
    "reboot": "reboot required",
    "ip": "10.1.2.3",
    "settings_tz": "Etc/UTC",
    "settings_host": "fv-az999-12",
    "settings_locale": "C.UTF-8",
    "checks": ["✓", " ", "✓", "✓", " ", "✓", "✓", " ", "✓"],
}

V_ROCKY = {
    "os_line1": "Rocky Linux 9.4 (Blue Onyx)",
    "os_line2": "(rhel, dnf)",
    "kernel": "5.14.0-427.el9.x86_64",
    "arch": "x86_64",
    "cpu_line1": "AMD EPYC",
    "cpu_line2": "7B12 64-Core Processor",
    "virt": "none",
    "hostname": "ci runner 07",
    "uptime": "12d 3h 5m",
    "load_avg": "0.10 / 0.20 / 0.30",
    "tz": "America/Denver",
    "ram": "1.2 GiB / 4.0 GiB",
    "swap": "0.2 GiB / 1.0 GiB",
    "disk": "20.1 GiB / 60.0 GiB",
    "ram_short": "1.2/4.0G",
    "disk_short": "20.1/60.0G",
    "cpu_pct": "3",
    "ram_pct": "30",
    "disk_pct": "34",
    "load0": "0.10",
    "os_host": "Rocky Linux 9 • host",
    "firewall": "ACTIVE (firewalld, 6 rules)",
    "ssh": "port 2222 │ key-only │ root: no",
    "fail2ban": "active",
    "mac_label": "SELinux",
    "mac": "Permissive",
    "services": "all healthy",
    "reboot": "up to date",
    "ip": "203.0.113.9",
    "settings_tz": "America/Denver",
    "settings_host": "ci runner 07",
    "settings_locale": "",
    "checks": ["✓", "✓", "✓", "✓", "✓", "✓", "✓", "✓", "✓"],
}


def res_row(label, value, width=49):
    inner = width - 2
    body = f" {label}"
    gap = max(1, inner - len(body) - len(value) - 1)
    return card_row(width, body + " " * gap + value)


def build_dashboard(v):
    lines = blank_lines()
    write(lines, 3, 25, box_top("OS & Hardware", 50))
    write(lines, 3, 76, box_top("Resources", 49))
    os_rows = [
        f" Distro ──────── {v['os_line1']}",
        f" {v['os_line2']}",
        f" Kernel ────────────── {v['kernel']}",
        f" Architecture ─────────────── {v['arch']}",
        f" CPU ── {v['cpu_line1']}",
        f" {v['cpu_line2']}",
        f" Virtualization ──────────── {v['virt']}",
        f" Hostname ───────────────── {v['hostname']}",
        f" Uptime ─────────────────── {v['uptime']}",
        f" Load average ───────────── {v['load_avg']}",
        f" Timezone ───────────────── {v['tz']}",
    ]
    for i, content in enumerate(os_rows):
        write(lines, 4 + i, 25, card_row(50, content))

    resources = [
        res_row("RAM", v["ram"]),
        card_row(49, " [" + "█" * 6 + "·" * 18 + f"] {v['ram_pct']}%"),
        card_row(49, " "),
        res_row("Swap / ZRAM", v["swap"]),
        card_row(49, " [" + "·" * 24 + "] --"),
        card_row(49, " "),
        res_row("Disk /", v["disk"]),
        card_row(49, " [" + "█" * 10 + "·" * 14 + f"] {v['disk_pct']}%"),
    ]
    for i, content in enumerate(resources):
        write(lines, 4 + i, 76, content)

    write(lines, 32, 25, box_bottom(50))
    write(lines, 32, 76, box_bottom(49))

    write(lines, 33, 25, box_top("Server Status", 100))
    status_rows = [
        f" Firewall ─────────────────────────────────────────────────────── {v['firewall']}",
        f" SSH ──────────────────────────────────────────────────── {v['ssh']}",
        f" Fail2ban ─────────────────────────────────────────────────────── {v['fail2ban']}",
        f" {v['mac_label']} ─────────────────────────────────────────────────────── {v['mac']}",
        f" Services ─────────────────────────────────────────────────────── {v['services']}",
        f" Reboot ────────────────────────────────────────────────────────── {v['reboot']}",
        f" Primary IP ─────────────────────────────────────────────────────── {v['ip']}",
    ]
    for i, content in enumerate(status_rows):
        write(lines, 34 + i, 25, card_row(100, content))
    write(lines, 41, 25, box_bottom(100))
    write(lines, 43, 0, telemetry_line(v))
    return to_rows(lines)


def settings_row(label, value):
    inner = 71 - 2
    prefix = f" ├─ {label} "
    if value:
        fill = max(1, inner - len(prefix) - len(value) - 1)
        body = prefix + "─" * fill + " " + value
    else:
        body = prefix + "─" * max(1, inner - len(prefix) - 2) + " "
    return body[:inner].ljust(inner)


def build_setup(v):
    lines = blank_lines()
    write(lines, 3, 25, box_top("Modules (7/9)", 26))
    items = ["proxy", "system", "packages", "memory", "tuned",
             "systemd", "ssh", "security", "containers"]
    for i, (item, mark) in enumerate(zip(items, v["checks"])):
        write(lines, 4 + i, 25, card_row(26, f" [{mark}] {item}"))
    write(lines, 39, 25, card_row(26, " [a] All [n] None"))
    write(lines, 40, 25, box_bottom(26))

    write(lines, 3, 54, box_top("System settings", 71))
    write(lines, 9, 54, card_row(71, settings_row("Timezone", v["settings_tz"])))
    write(lines, 11, 54, card_row(71, settings_row("Hostname", v["settings_host"])))
    write(lines, 12, 54, card_row(71, settings_row("Locale", v["settings_locale"])))
    write(lines, 40, 54, box_bottom(71))
    write(lines, 43, 0, telemetry_line(v))
    return to_rows(lines)


def joined(rows):
    return "\n".join(rs.text_of(r) for r in rows)


class SanitizerTests(unittest.TestCase):
    def assert_demo_dashboard(self, rows):
        rs.check(rows, "dashboard")
        text = joined(rows)
        self.assertIn("Fedora Linux 41", text)
        self.assertIn("AMD EPYC 7B12 64-Core Processor", text)
        self.assertIn("vps-01", text)
        self.assertIn("Europe/Rome", text)
        self.assertIn("3.0 GiB / 8.0 GiB", text)
        self.assertIn("0.5 GiB / 4.0 GiB", text)
        self.assertIn("44.5 GiB / 50.0 GiB", text)
        self.assertIn("ACTIVE (ufw, 4 rules)", text)
        self.assertIn("port 2222 │ key-only │ root: no", text)
        self.assertIn("SELinux", text)
        self.assertIn("Enforcing (targeted)", text)
        self.assertNotIn("AppArmor", text)
        self.assertIn("192.0.2.10", text)
        self.assertIn("Fedora 41 • vps-01", text)
        self.assertIn("3.0/8.0G", text)
        self.assertIn("44.5/50.0G", text)
        # Every meter's trailing percentage sits right next to `]`.
        for y in range(ROWS):
            s = rs.text_of(rows[y])
            for m in re.finditer(r"\]\s+(\d+%)", s):
                self.assertTrue(m.group(0).startswith("] "))
        # The old host data is gone.
        for bad in ("Ubuntu 24", "fv-az", "Rocky Linux", "820M", "44.5/72.4G",
                    "1.9 GiB / 15.6 GiB"):
            self.assertNotIn(bad, text)

    def test_ubuntu_dashboard(self):
        rows = build_dashboard(V_UBUNTU)
        rs.sanitize_dashboard(rows)
        self.assert_demo_dashboard(rows)
        # The wrapped Distro / CPU continuation rows were cleared.
        text = joined(rows)
        self.assertNotIn("(debian, apt)", text)
        self.assertNotIn("9B14 96-Core Processor", text)
        # Unconfigured swap `--` was replaced, and its meter got a percentage.
        self.assertNotIn("Swap / ZRAM                 --", text)

    def test_rocky_dashboard(self):
        rows = build_dashboard(V_ROCKY)
        rs.sanitize_dashboard(rows)
        self.assert_demo_dashboard(rows)
        self.assertNotIn("ci runner 07", joined(rows))
        self.assertNotIn("Rocky Linux 9", joined(rows))

    def test_seven_row_server_status_normalizes_apparmor_to_selinux(self):
        rows = build_dashboard(V_UBUNTU)
        card = rs.find_card(rows, "Server Status")
        self.assertIsNotNone(card)
        top, bottom, left, right = card
        labels = []
        for y in range(top + 1, bottom):
            interior = rs.text_of(rows[y])[left + 1:right].strip()
            if interior:
                labels.append(interior.split()[0])
        self.assertEqual(len(labels), 7, labels)
        self.assertIn("AppArmor", labels)
        rs.sanitize_dashboard(rows)
        status_line = next(
            rs.text_of(r) for r in rows if "SELinux" in rs.text_of(r)
            and "Enforcing (targeted)" in rs.text_of(r)
        )
        self.assertIn("SELinux", status_line)
        self.assertIn("Enforcing (targeted)", status_line)
        self.assertNotIn("AppArmor", joined(rows))

    def test_ubuntu_setup(self):
        rows = build_setup(V_UBUNTU)
        rs.sanitize_setup(rows)
        rs.check(rows, "setup")
        text = joined(rows)
        self.assertIn("Modules (7/9)", text)
        self.assertIn("Europe/Rome", text)
        self.assertIn("en_GB.UTF-8", text)
        self.assertNotIn("fv-az", text)
        self.assertNotIn("Etc/UTC", text)
        self.assertNotIn("C.UTF-8", text)
        self.assertIn("Fedora 41 • vps-01", text)

        marks = []
        for y in range(4, 13):
            marks += re.findall(r"\[([ ✓])\]", rs.text_of(rows[y]))
        self.assertEqual(marks, [" ", "✓", "✓", "✓", "✓", "✓", "✓", "✓", " "])

        for y in (9, 11, 12):
            line = rs.text_of(rows[y])
            self.assertEqual(line[124], "│")
            self.assertIn("─", line)
        self.assertIn("Europe/Rome", rs.text_of(rows[9]))
        self.assertIn("vps-01", rs.text_of(rows[11]))
        self.assertIn("en_GB.UTF-8", rs.text_of(rows[12]))

    def test_rocky_setup(self):
        rows = build_setup(V_ROCKY)
        rs.sanitize_setup(rows)
        rs.check(rows, "setup")
        text = joined(rows)
        self.assertNotIn("Rocky Linux 9", text)
        self.assertNotIn("ci runner 07", text)
        self.assertNotIn("America/Denver", text)
        self.assertIn("Europe/Rome", text)
        self.assertIn("vps-01", text)
        self.assertIn("en_GB.UTF-8", text)
        marks = []
        for y in range(4, 13):
            marks += re.findall(r"\[([ ✓])\]", rs.text_of(rows[y]))
        self.assertEqual(marks, [" ", "✓", "✓", "✓", "✓", "✓", "✓", "✓", " "])
        # Empty Locale value still gets replaced, keeping the right border.
        self.assertEqual(rs.text_of(rows[12])[124], "│")

    def test_header_runner_badge_is_sanitized_preserving_width(self):
        lines = blank_lines()
        write(lines, 1, 0, "│ ◆ temper v0.6.0-pre.22  SECURITY › SELinux        👤 runner  [i] About │")
        rows = to_rows(lines)
        before = rs.text_of(rows[1])
        rs.sanitize_common(rows)
        rs.check(rows, "dashboard")
        after = rs.text_of(rows[1])
        self.assertEqual(len(before), len(after))
        self.assertNotIn("runner", after)
        self.assertIn("👤 root  ", after)
        self.assertIn("[i] About", after)

        lines = blank_lines()
        write(lines, 1, 0, "│ temper  SYSTEM › Containers           user: runner  [i] About │")
        rows = to_rows(lines)
        before = rs.text_of(rows[1])
        rs.sanitize_common(rows)
        rs.check(rows, "dashboard")
        after = rs.text_of(rows[1])
        self.assertEqual(len(before), len(after))
        self.assertNotIn("runner", after)
        self.assertIn("user: root  ", after)

    def test_sanitize_common_finds_telemetry_dynamically(self):
        lines = blank_lines()
        write(lines, 27, 0, telemetry_line(V_UBUNTU))
        rows = to_rows(lines)
        rs.sanitize_common(rows)
        rs.check(rows, "common")
        line = rs.text_of(rows[27])
        self.assertIn("CPU [", line)
        self.assertIn("3.0/8.0G", line)
        self.assertIn("44.5/50.0G", line)
        self.assertIn("Fedora 41 • vps-01", line)
        self.assertNotIn("Ubuntu 24", line)
        self.assertNotIn("fv-az", line)
        self.assertNotIn("820M", line)
        self.assertNotIn("44.5/72.4G", line)
        # Untouched neighboring rows stay blank.
        self.assertEqual(rs.text_of(rows[26]).strip(), "")


if __name__ == "__main__":
    unittest.main()
