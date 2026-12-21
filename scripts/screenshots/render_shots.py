#!/usr/bin/env python3
"""Render the captured TUI screens into docs/screenshots/*.png.

Every machine-specific value (hostname, address, hardware, sizes...) is
replaced with a fixed demo value, so the committed screenshots are identical
no matter which machine (or CI runner) produced them and never leak the real
host's details.
"""
import argparse
import os
import re
import sys

from ansi import parse, resolve_defaults
from render import Renderer

W = 125
ROWS = 45

# fixed demo machine
DEMO = {
    "os": "Fedora Linux 41",
    "os_short": "Fedora 41",
    "host": "vps-01",
    "tz": "Europe/Rome",
    "cpu": "AMD EPYC 7B12 64-Core Processor",
    "cores": "(128 cores)",
    "kernel": "6.11.4-201.fc41.x86_64",
    "ip": "192.0.2.10",
    "ram": "3.0 GiB / 8.0 GiB",
    "swap": "0.5 GiB / 4.0 GiB",
    "disk": "44.5 GiB / 50.0 GiB",
    "uptime": "4d 6h 12m",
    "load": "0.42 / 0.31 / 0.18",
    "ram_pct": 0.38,
    "swap_pct": 0.125,
    "disk_pct": 0.89,
}

# anything here may never survive into a committed screenshot
FORBIDDEN = ["Tehran", "192.168", "Ryzen", "9900X", "fc45", "Fedora 45", "30.2",
             "929", "832", "825", "12.3", "11.5", "5.5 GiB", "• pc", "hostname pc"]


def text_of(row):
    return "".join(c[0] for c in row)


def replace(rows, r, pat, repl, color=None, align="left"):
    """Replace the first match of pat in row r, keeping the surrounding chrome."""
    row = rows[r]
    s = text_of(row)
    m = re.search(pat, s) if isinstance(pat, str) else pat.search(s)
    if not m:
        raise SystemExit(f"row {r}: pattern {pat!r} not found in {s!r}")
    replace_span(rows, r, m.start(), m.end(), repl, color, align)


def replace_span(rows, r, start, end, repl, color=None, align="left"):
    """Replace cells [start, end) of row r, keeping the chrome around them."""
    row = rows[r]
    new_start = end - len(repl) if align == "right" else start
    span_lo = min(start, new_start)
    span_hi = max(end, new_start + len(repl))
    bg = row[start][2]
    fg_first = row[start][1]
    for c in range(span_lo, span_hi):
        if c < len(row):
            row[c] = (" ", fg_first, bg, False)
    for i, ch in enumerate(repl):
        c = new_start + i
        fg = color or row[min(c, end - 1)][1]
        if fg == bg:
            fg = fg_first
        row[c] = (ch, fg, bg, False)


def meter(rows, r, frac, bracket_col=None):
    """Rewrite a [███···] meter with a new fill fraction."""
    row = rows[r]
    cols = [c for c, cell in enumerate(row) if cell[0] == "["]
    if not cols:
        return
    start = min(cols, key=lambda c: abs(c - bracket_col)) if bracket_col is not None else cols[0]
    end = next(c for c in range(start, len(row)) if row[c][0] == "]")
    width = end - start - 1
    filled = next((row[c][1] for c in range(start + 1, end) if row[c][0] == "█"), None)
    empty = next((row[c][1] for c in range(start + 1, end) if row[c][0] == "·"), None)
    # fully filled or fully empty meters don't contain the other shade - fall back
    filled = filled or (0x38, 0xbd, 0xf8)
    empty = empty or (0x94, 0xa3, 0xb8)
    n = round(frac * width)
    for i in range(width):
        ch = "█" if i < n else "·"
        rows[r][start + 1 + i] = (ch, filled if i < n else empty, row[start + 1 + i][2], False)


# `Label ───── value │` rows: replace just the value, keeping label + dashes.
DASHBOARD_VALUES = [
    # (row, label, mode, replacement, align)  mode: "rest" = value to the card edge, "token" = one word
    (4, "Distro", "rest", DEMO["os"] + "  (rhel, dnf)", "right"),
    (5, "Kernel", "rest", DEMO["kernel"], "right"),
    (7, "CPU", "rest", DEMO["cpu"], "left"),
    (10, "Hostname", "token", DEMO["host"], "right"),
    (11, "Uptime", "rest", DEMO["uptime"], "right"),
    (12, "Load average", "rest", DEMO["load"], "right"),
    (13, "Timezone", "token", DEMO["tz"], "right"),
    (9, "Virtualization", "rest", "none", "right"),
]

SETUP_VALUES = [
    (9, "Timezone", "token", DEMO["tz"], "right"),
    (11, "Hostname", "token", DEMO["host"], "right"),
    (12, "Locale", "token", "en_GB.UTF-8", "right"),
]


def label_values(rows, rules):
    for r, label, mode, repl, align in rules:
        s = text_of(rows[r])
        m = re.search(re.escape(label) + r" ", s)
        if not m:
            raise SystemExit(f"row {r}: label {label!r} not found in {s!r}")
        j = m.end()
        while j < len(s) and s[j] in "─ ":
            j += 1
        if mode == "token":
            tok = re.match(r"\S+", s[j:])
            end = j + len(tok.group())
        else:
            end = s.index("│", j)
            while end > j and s[end - 1] == " ":
                end -= 1
        replace_span(rows, r, j, end, repl, align=align)


def sanitize_common(rows):
    """Rules shared by every screen."""
    replace(rows, 43, r"\d+(?:\.\d+)?/\d+(?:\.\d+)?G \d+%", "3.0/8.0G 38%")
    replace(rows, 43, r"\d+/\d+G \d+%", "44/50G 89%")
    replace(rows, 43, r"Load [\d.]+", "Load 0.12")
    replace(rows, 43, r"↓[^ ]+ ↑[^ ]+", "↓2.4K ↑860")
    replace(rows, 43, r"\S+(?: \S+)? • \S+(?= *│$)", f"{DEMO['os_short']} • {DEMO['host']}",
            align="right")


def sanitize_dashboard(rows):
    label_values(rows, DASHBOARD_VALUES)
    replace(rows, 4, r"(?<=RAM ) +[^│]+?(?= +\│)", DEMO["ram"])
    replace(rows, 7, r"(?<=Swap / ZRAM ) +[^│]+?(?= +\│)", DEMO["swap"])
    replace(rows, 10, r"(?<=Disk / ) +[^│]+?(?= +\│)", DEMO["disk"])
    replace(rows, 8, r"\(\d+ cores\)", DEMO["cores"])
    replace(rows, 39, r"(?<=Primary IP )[─ ]*\S+", DEMO["ip"], align="right")
    meter(rows, 5, DEMO["ram_pct"])
    meter(rows, 8, DEMO["swap_pct"])
    meter(rows, 11, DEMO["disk_pct"])
    sanitize_common(rows)


def sanitize_setup(rows):
    label_values(rows, SETUP_VALUES)
    # module checklist: fixed demo selection instead of this host's applied state
    demo_modules = {4: " ", 5: "✓", 6: "✓", 7: "✓", 8: "✓", 9: "✓", 10: "✓", 11: "✓", 12: " "}
    for r, mark in demo_modules.items():
        replace(rows, r, r"(?<=│ \[)[ ✓](?=\])", mark)
    replace(rows, 3, r"Modules \(\d+/\d+\)", "Modules (7/9)")
    sanitize_common(rows)


def check(rows, name):
    joined = "\n".join(text_of(r) for r in rows)
    left = [w for w in FORBIDDEN if w in joined]
    if left:
        raise SystemExit(f"{name}: private data left in output: {left}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cap-dir", default="target/shots/cap")
    ap.add_argument("--out-dir", default="docs/screenshots")
    args = ap.parse_args()
    os.makedirs(args.out_dir, exist_ok=True)
    for name, fn in (("dashboard", sanitize_dashboard), ("setup", sanitize_setup)):
        path = os.path.join(args.cap_dir, f"{name}.ansi")
        with open(path, encoding="utf-8") as f:
            rows = resolve_defaults(parse(f.read()), W)[:ROWS]
        fn(rows)
        check(rows, name)
        img = Renderer().draw(rows, rows[0][0][2], cols=W)
        out = os.path.join(args.out_dir, f"{'system' if name == 'dashboard' else name}.png")
        img.save(out)
        print("wrote", out, img.size)


if __name__ == "__main__":
    main()
