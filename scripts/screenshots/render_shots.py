#!/usr/bin/env python3
"""Render the captured TUI screens into docs/screenshots/*.png.

Every machine-specific value (hostname, address, hardware, sizes...) is
replaced with a fixed demo value, so the committed screenshots are identical
no matter which machine (or CI runner) produced them and never leak the real
host's details.

Nothing here depends on a fixed row/column: cards are located by their box
borders and fields by their labels, so a wrapped distro name or a differently
sized terminal on a CI runner cannot break the sanitizer.
"""
import argparse
import os
import re
import socket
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
    "arch": "x86_64",
    "kernel": "6.11.4-201.fc41.x86_64",
    "ip": "192.0.2.10",
    "ram": "3.0 GiB / 8.0 GiB",
    "swap": "0.5 GiB / 4.0 GiB",
    "disk": "44.5 GiB / 50.0 GiB",
    "ram_short": "3.0/8.0G",
    "disk_short": "44.5/50.0G",
    "uptime": "4d 6h 12m",
    "load": "0.42 / 0.31 / 0.18",
    "cpu_pct": 0.12,
    "ram_pct": 0.38,
    "swap_pct": 0.125,
    "disk_pct": 0.89,
}

# anything here may never survive into a committed screenshot
FORBIDDEN = ["Tehran", "192.168", "Ryzen", "9900X", "fc45", "Fedora 45", "30.2",
             "929", "832", "825", "12.3", "11.5", "5.5 GiB", "• pc", "hostname pc",
             "fv-az", "runner", "azure", "Ubuntu 24"]
_hostname = socket.gethostname()
if _hostname and _hostname != DEMO["host"]:
    FORBIDDEN.append(_hostname)

# semantic palette (kept in sync with the TUI's 5-tier colours)
FG = (0xe2, 0xe8, 0xf0)
MUTED = (0x94, 0xa3, 0xb8)
GREEN = (0x4a, 0xde, 0x80)
BLUE = (0x38, 0xbd, 0xf8)
METER_FILL = (0x38, 0xbd, 0xf8)
METER_EMPTY = (0x94, 0xa3, 0xb8)

OS_LABELS = ["Distro", "Kernel", "Architecture", "CPU", "Virtualization",
             "Hostname", "Uptime", "Load average", "Timezone"]


def text_of(row):
    return "".join(c[0] for c in row)


def bg_at(rows, y, x):
    row = rows[y]
    if 0 <= x < len(row):
        return row[x][2]
    return row[0][2] if row else (0x0f, 0x17, 0x2a)


def find_card(rows, title):
    """Locate a titled card by its top border and matching bottom border.

    Returns (top_y, bottom_y, left_x, right_x) or None.
    """
    pat = re.compile(r"┌[─ ]*" + re.escape(title))
    for y, row in enumerate(rows):
        s = text_of(row)
        m = pat.search(s)
        if not m:
            continue
        left_x = m.start()
        right_x = s.find("┐", m.end())
        if right_x < 0:
            continue
        for by in range(y + 1, len(rows)):
            line = text_of(rows[by])
            if left_x < len(line) and line[left_x] == "└":
                rx = line.find("┘", left_x)
                if rx >= 0:
                    return (y, by, left_x, rx)
    return None


def set_interior(rows, y, left, right, cells):
    """Write cells across the card interior, leaving the side borders intact."""
    row = rows[y]
    for i, cell in enumerate(cells):
        c = left + 1 + i
        if c < right and c < len(row):
            row[c] = cell


def clear_interior(rows, y, left, right, bg):
    row = rows[y]
    for c in range(left + 1, right):
        if c < len(row):
            row[c] = (" ", row[c][1], bg, False)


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
        if c < len(row):
            fg = color or row[min(c, end - 1)][1]
            if fg == bg:
                fg = fg_first
            row[c] = (ch, fg, bg, False)


def make_label_line(width, label, value, label_color, value_color, bg, align="right"):
    """Build a single-line `Label ──── Value` interior, right- or left-aligned.

    One column is reserved at each side so the content never touches the card
    border, matching the TUI's own padding.
    """
    inner = max(1, width - 2)
    label_text = f"{label} "
    value = value[: max(0, inner - len(label_text))]
    if align == "right":
        fill = max(0, inner - len(label_text) - len(value) - 1)
        body = label_text + "─" * fill + " " + value
        value_start = len(label_text) + fill + 1
    else:
        lead = "── "
        body = label_text + lead + value
        value_start = len(label_text) + len(lead)
    body_cells = []
    for i, ch in enumerate(body[:inner]):
        fg = label_color if i < value_start else value_color
        body_cells.append((ch, fg, bg, False))
    while len(body_cells) < inner:
        body_cells.append((" ", label_color, bg, False))
    cells = [(" ", label_color, bg, False)] + body_cells[:inner] + [(" ", label_color, bg, False)]
    while len(cells) < width:
        cells.append((" ", label_color, bg, False))
    return cells[:width]


def meter_in(rows, y, left, right, frac):
    """Rewrite a [███···] meter within [left, right]; return the closing `]`."""
    row = rows[y]
    limit = min(right, len(row))
    start = next((c for c in range(left + 1, limit) if row[c][0] == "["), None)
    if start is None:
        return None
    end = next((c for c in range(start + 1, limit) if row[c][0] == "]"), None)
    if end is None:
        return None
    width = end - start - 1
    if width <= 0:
        return None
    filled = next((row[c][1] for c in range(start + 1, end) if row[c][0] == "█"), METER_FILL)
    empty = next((row[c][1] for c in range(start + 1, end) if row[c][0] == "·"), METER_EMPTY)
    n = round(frac * width)
    for i in range(width):
        ch = "█" if i < n else "·"
        rows[y][start + 1 + i] = (ch, filled if i < n else empty, row[start + 1 + i][2], False)
    return end


def draw_meter_line(rows, y, left, right, frac, width, bg):
    """Draw a fresh meter for a host that has none (e.g. unconfigured swap)."""
    inner = max(1, right - left - 1)
    width = max(4, min(width, inner - 8))
    n = round(frac * width)
    cells = [("[", MUTED, bg, False)]
    for i in range(width):
        ch = "█" if i < n else "·"
        cells.append((ch, METER_FILL if i < n else METER_EMPTY, bg, False))
    cells.append(("]", MUTED, bg, False))
    cells.extend((ch, BLUE, bg, False) for ch in f" {round(frac * 100)}%")
    while len(cells) < inner:
        cells.append((" ", FG, bg, False))
    set_interior(rows, y, left, right, cells[:inner])


def rewrite_percent(rows, y, close_idx, end, pct, bg):
    """Rewrite the trailing `NN%` after a meter, within [close_idx, end)."""
    row = rows[y]
    start = close_idx + 1
    end = min(end, len(row))
    for c in range(start, end):
        row[c] = (" ", row[c][1], bg, False)
    for i, ch in enumerate(f" {pct}%"):
        c = start + i
        if c < end:
            row[c] = (ch, BLUE, bg, False)


def rewrite_value_in_card(rows, y, left, right, label, value, color=None):
    """Replace the value after `label` inside a card, right-aligned at the border."""
    row = rows[y]
    s = text_of(row)
    m = re.search(re.escape(label) + r" ", s[left:right])
    if not m:
        return
    min_start = left + m.end()
    if min_start >= right - 1:
        return
    end = right - 1  # last writable column is end - 1; right-1 stays blank
    old = min_start
    while old < end and s[old] == " ":
        old += 1
    bg = row[min(old, end - 1)][2]
    fg = color or row[min(old, end - 1)][1]
    if fg == bg:
        fg = FG
    new_start = max(min_start, end - len(value))
    for c in range(min_start, right):
        if c < len(row) and c < right:
            row[c] = (" ", row[c][1], bg, False)
    for i, ch in enumerate(value[: end - new_start]):
        c = new_start + i
        if c < end:
            row[c] = (ch, fg, bg, False)


def rewrite_label_value(rows, y, label, value, right=None):
    """Rewrite a `Label ──── value │` row, preserving the leader and border.

    The value is right-aligned against the border, one column inside it. A
    longer demo value eats into the leader; a shorter one extends it, exactly
    like the TUI's own right alignment.
    """
    row = rows[y]
    s = text_of(row)
    m = re.search(re.escape(label) + r" ", s)
    if not m:
        return False
    border = right if right is not None else s.rfind("│")
    if border < 0:
        border = len(s)
    end = border - 1  # last content column is end - 1, border-1 stays blank
    zone_start = m.end()
    if zone_start >= end:
        return False
    bg = row[zone_start][2]
    value = value[: max(0, end - zone_start - 2)]
    value_start = max(zone_start + 1, end - len(value))
    for c in range(zone_start, end):
        row[c] = ("─", row[c][1], bg, False)
    row[value_start - 1] = (" ", row[value_start - 1][1], bg, False)
    for i, ch in enumerate(value):
        c = value_start + i
        if c < end:
            row[c] = (ch, row[c][1], bg, False)
    return True


def os_value(label):
    return {
        "Distro": f"{DEMO['os']}  (rhel, dnf)",
        "Kernel": DEMO["kernel"],
        "Architecture": DEMO["arch"],
        "CPU": DEMO["cpu"],
        "Virtualization": "none",
        "Hostname": DEMO["host"],
        "Uptime": DEMO["uptime"],
        "Load average": DEMO["load"],
        "Timezone": DEMO["tz"],
    }[label]


def sanitize_os_card(rows, card):
    top, bottom, left, right = card
    width = right - left - 1
    for y in range(top + 1, bottom):
        interior = text_of(rows[y])[left + 1:right]
        stripped = interior.strip()
        label = next((l for l in OS_LABELS if stripped == l or stripped.startswith(l + " ")), None)
        bg = bg_at(rows, y, left + 1)
        if label is None:
            # blank spacer or a wrapped continuation of a long value
            clear_interior(rows, y, left, right, bg)
            continue
        align = "right"
        cells = make_label_line(width, label, os_value(label), MUTED, FG, bg, align=align)
        set_interior(rows, y, left, right, cells)


def sanitize_resources_card(rows, card):
    top, bottom, left, right = card
    specs = [
        ("RAM", "ram", "ram_pct"),
        ("Swap / ZRAM", "swap", "swap_pct"),
        ("Disk /", "disk", "disk_pct"),
    ]
    meter_width = None
    for label, value_key, pct_key in specs:
        label_y = None
        for y in range(top + 1, bottom):
            interior = text_of(rows[y])[left + 1:right].strip()
            if interior == label or interior.startswith(label + " "):
                label_y = y
                break
        if label_y is None:
            continue
        rewrite_value_in_card(rows, label_y, left, right, label, DEMO[value_key])
        meter_y = label_y + 1
        if meter_y >= bottom:
            continue
        bg = bg_at(rows, meter_y, left + 1)
        end = meter_in(rows, meter_y, left, right, DEMO[pct_key])
        if end is None:
            draw_meter_line(rows, meter_y, left, right, DEMO[pct_key], meter_width or 24, bg)
        else:
            start = next((c for c in range(left + 1, right) if rows[meter_y][c][0] == "["), left + 1)
            meter_width = end - start - 1
            rewrite_percent(rows, meter_y, end, right, round(DEMO[pct_key] * 100), bg)


def sanitize_status_card(rows, card):
    top, bottom, left, right = card
    width = right - left - 1
    specs = [
        (("Firewall",), "Firewall", "ACTIVE (ufw, 4 rules)", GREEN),
        (("SSH",), "SSH", "port 2222 │ key-only │ root: no", BLUE),
        (("Fail2ban",), "Fail2ban", "active", GREEN),
        # The demo machine is Fedora (SELinux); normalize captured AppArmor /
        # generic MAC rows from CI hosts to the same SELinux status row.
        (("SELinux", "SELinux/MAC", "AppArmor", "MAC"), "SELinux",
         "Enforcing (targeted)", GREEN),
        (("Services",), "Services", "all healthy", GREEN),
        (("Reboot",), "Reboot", "up to date", GREEN),
        (("Primary IP",), "Primary IP", DEMO["ip"], BLUE),
    ]
    for labels, label, value, color in specs:
        for y in range(top + 1, bottom):
            interior = text_of(rows[y])[left + 1:right].strip()
            if any(interior == l or interior.startswith(l + " ") for l in labels):
                bg = bg_at(rows, y, left + 1)
                cells = make_label_line(width, label, value, MUTED, color, bg, align="right")
                set_interior(rows, y, left, right, cells)
                break


def find_telemetry_row(rows):
    for y, row in enumerate(rows):
        s = text_of(row)
        if "CPU [" in s and "Load " in s:
            return y
    return None


def rewrite_tail(rows, y, start, end, text):
    row = rows[y]
    bg = bg_at(rows, y, start)
    end = min(end, len(row))
    for c in range(start, end):
        row[c] = (" ", row[c][1], bg, False)
    pos = max(start, end - len(text))
    for i, ch in enumerate(text):
        c = pos + i
        if c < end:
            row[c] = (ch, FG, bg, False)


def meter_cells(width, frac, bg, fill, empty):
    n = round(frac * width)
    return [("█" if i < n else "·", fill if i < n else empty, bg, False)
            for i in range(width)]


def sanitize_header(rows):
    """Replace a leaked CI sudo user in the header target badge with root.

    The TUI runs under `sudo`, so an unsanitized environment can render
    `👤 runner` or `user: runner` in the top bar. Keep the badge's exact cell
    width by padding the shorter replacement.
    """
    for y in range(min(5, len(rows))):
        row = rows[y]
        cells = []
        for idx, cell in enumerate(row):
            if cell[0] == "":
                continue  # continuation cell of a wide glyph
            cells.append((idx, cell[0]))
        text = "".join(ch for _, ch in cells)
        for marker in ("👤 runner", "user: runner"):
            pos = text.find(marker)
            if pos < 0:
                continue
            user_start = pos + len(marker) - len("runner")
            start_idx = cells[user_start][0]
            fg = row[start_idx][1]
            bg = row[start_idx][2]
            replacement = "root"
            for i in range(len("runner")):
                cell_idx = cells[user_start + i][0]
                ch = replacement[i] if i < len(replacement) else " "
                row[cell_idx] = (ch, fg, bg, False)
            break


def sanitize_common(rows):
    """Rules shared by every screen (header badge and telemetry strip).

    The strip is rebuilt segment by segment between its `│` separators, so a
    longer demo value can never collide with the next segment's `NN%`.
    """
    sanitize_header(rows)
    y = find_telemetry_row(rows)
    if y is None:
        return
    row = rows[y]
    s = text_of(row)
    seps = [i for i, ch in enumerate(s) if ch == "│"]
    if len(seps) < 6:
        return
    bg = bg_at(rows, y, seps[0] + 1)

    # reuse the captured meter widths and colours
    meters = []
    for i in range(3):
        seg = s[seps[i] + 1:seps[i + 1]]
        a, b = seg.find("["), seg.find("]")
        width = max(4, b - a - 1) if 0 <= a < b else 6
        fill = next((row[c][1] for c in range(seps[i] + 1, seps[i + 1])
                     if row[c][0] == "█"), METER_FILL)
        empty = next((row[c][1] for c in range(seps[i] + 1, seps[i + 1])
                      if row[c][0] == "·"), METER_EMPTY)
        meters.append((width, fill, empty))

    def put(seg_index, content, color=FG):
        lo = seps[seg_index] + 1
        inner = seps[seg_index + 1] - lo - 1  # keep a trailing space before │
        cells = []
        for ch in content[:inner]:
            cells.append((ch, color, bg, False))
        cells += [(" ", color, bg, False)] * (inner - len(cells))
        for i, cell in enumerate(cells):
            row[lo + i] = cell
        row[lo + inner] = (" ", color, bg, False)

    def meter_segment(label, frac, suffix, seg_index):
        width, fill, empty = meters[seg_index]
        inner = seps[seg_index + 1] - seps[seg_index] - 2
        for mw in range(width, 3, -1):
            body = f" {label} ["
            tail = f"] {suffix}"
            if len(body) + mw + len(tail) <= inner:
                width = mw
                break
        cells = [(" ", MUTED, bg, False)]
        cells += [(ch, MUTED, bg, False) for ch in f"{label} ["]
        cells += meter_cells(width, frac, bg, fill, empty)
        cells += [("]", MUTED, bg, False), (" ", MUTED, bg, False)]
        cells += [(ch, BLUE, bg, False) for ch in suffix]
        while len(cells) < inner:
            cells.append((" ", FG, bg, False))
        lo = seps[seg_index] + 1
        for i, cell in enumerate(cells[:inner]):
            row[lo + i] = cell
        row[lo + inner] = (" ", FG, bg, False)

    meter_segment("CPU", DEMO["cpu_pct"], f"{round(DEMO['cpu_pct'] * 100)}%", 0)
    meter_segment("RAM", DEMO["ram_pct"],
                  f"{DEMO['ram_short']} {round(DEMO['ram_pct'] * 100)}%", 1)
    meter_segment("Disk", DEMO["disk_pct"],
                  f"{DEMO['disk_short']} {round(DEMO['disk_pct'] * 100)}%", 2)

    put(3, f" Load {DEMO['load'].split(' / ')[0]}")

    tail = f"{DEMO['os_short']} • {DEMO['host']}"
    width = seps[5] - seps[4] - 1
    lead = " ↓2.4K ↑860"
    body = lead + " " * max(1, width - len(lead) - len(tail) - 1) + tail
    put(4, body)


def sanitize_dashboard(rows):
    for title, fn in (("OS & Hardware", sanitize_os_card),
                      ("Resources", sanitize_resources_card),
                      ("Server Status", sanitize_status_card)):
        card = find_card(rows, title)
        if card is None:
            raise SystemExit(f"dashboard: card {title!r} not found")
        fn(rows, card)
    sanitize_common(rows)


def sanitize_setup(rows):
    modules = find_card(rows, "Modules")
    if modules is None:
        raise SystemExit("setup: Modules card not found")
    top, bottom, left, right = modules

    for y in range(top, bottom + 1):
        s = text_of(rows[y])
        m = re.search(r"Modules \(\d+/\d+\)", s)
        if m:
            replace_span(rows, y, m.start(), m.end(), "Modules (7/9)")
            break

    marks = [" "] + ["✓"] * 7 + [" "]
    idx = 0
    for y in range(top + 1, bottom):
        interior = text_of(rows[y])[left + 1:right]
        for m in re.finditer(r"\[[ ✓]\]", interior):
            if idx >= len(marks):
                break
            c = left + 1 + m.start() + 1
            if c < len(rows[y]):
                rows[y][c] = (marks[idx], rows[y][c][1], rows[y][c][2], False)
            idx += 1
        if idx >= len(marks):
            break

    settings = find_card(rows, "System settings") or find_card(rows, "Settings")
    right_bound = settings[3] if settings else None
    for label, value in (("Timezone", DEMO["tz"]),
                         ("Hostname", DEMO["host"]),
                         ("Locale", "en_GB.UTF-8")):
        for y in range(len(rows)):
            if rewrite_label_value(rows, y, label, value, right_bound):
                break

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
