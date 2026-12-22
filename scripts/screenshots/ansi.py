#!/usr/bin/env python3
"""Parse a tmux capture (-e, ANSI) into a cell grid: (char, fg, bg, bold) per cell."""
import sys
import unicodedata

# xterm 256-color palette
BASE16 = [
    (0x00, 0x00, 0x00), (0x80, 0x00, 0x00), (0x00, 0x80, 0x00), (0x80, 0x80, 0x00),
    (0x00, 0x00, 0x80), (0x80, 0x00, 0x80), (0x00, 0x80, 0x80), (0xc0, 0xc0, 0xc0),
    (0x80, 0x80, 0x80), (0xff, 0x00, 0x00), (0x00, 0xff, 0x00), (0xff, 0xff, 0x00),
    (0x00, 0x00, 0xff), (0xff, 0x00, 0xff), (0x00, 0xff, 0xff), (0xff, 0xff, 0xff),
]


def color256(n):
    if n < 16:
        return BASE16[n]
    if n < 232:
        n -= 16
        r, g, b = n // 36, (n // 6) % 6, n % 6
        conv = lambda v: 0 if v == 0 else 55 + v * 40
        return (conv(r), conv(g), conv(b))
    v = 8 + (n - 232) * 10
    return (v, v, v)


class Attr:
    __slots__ = ("fg", "bg", "bold", "reverse")

    def __init__(self):
        self.fg = None
        self.bg = None
        self.bold = False
        self.reverse = False

    def copy(self):
        a = Attr()
        a.fg, a.bg, a.bold, a.reverse = self.fg, self.bg, self.bold, self.reverse
        return a


def apply_sgr(attr, params):
    if not params:
        params = [0]
    i = 0
    while i < len(params):
        p = params[i]
        if p == 0:
            attr.fg = attr.bg = None
            attr.bold = False
            attr.reverse = False
        elif p == 1:
            attr.bold = True
        elif p == 7:
            attr.reverse = True
        elif p == 22:
            attr.bold = False
        elif p == 27:
            attr.reverse = False
        elif p in (2, 3, 4, 5, 8, 9):
            pass  # dim/italic/underline/blink/strike not modeled
        elif 30 <= p <= 37:
            attr.fg = BASE16[p - 30]
        elif p == 39:
            attr.fg = None
        elif 40 <= p <= 47:
            attr.bg = BASE16[p - 40]
        elif p == 49:
            attr.bg = None
        elif 90 <= p <= 97:
            attr.fg = BASE16[p - 90 + 8]
        elif 100 <= p <= 107:
            attr.bg = BASE16[p - 100 + 8]
        elif p in (38, 48):
            if i + 1 < len(params) and params[i + 1] == 5:
                col = color256(params[i + 2])
                i += 2
            elif i + 1 < len(params) and params[i + 1] == 2:
                col = tuple(params[i + 2:i + 5])
                i += 4
            else:
                col = None
            if p == 38:
                attr.fg = col
            else:
                attr.bg = col
        i += 1


def is_wide(ch):
    return unicodedata.east_asian_width(ch) in "WF"


def parse(text):
    """-> list of rows; row = list of (char, fg, bg, bold)"""
    rows = [[]]
    attr = Attr()
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == "\x1b":
            if i + 1 < n and text[i + 1] == "[":
                j = i + 2
                while j < n and not ("@" <= text[j] <= "~"):
                    j += 1
                if j < n and text[j] == "m":
                    params = [int(x) if x else 0 for x in text[i + 2:j].split(";")]
                    apply_sgr(attr, params)
                i = j + 1
                continue
            i += 2
            continue
        if ch == "\n":
            rows.append([])
            i += 1
            continue
        if ch == "\r":
            i += 1
            continue
        fg, bg = attr.fg, attr.bg
        if attr.reverse:
            # SGR 7 swaps the foreground and background of the emitted cell.
            fg, bg = bg, fg
        rows[-1].append((ch, fg, bg, attr.bold))
        if is_wide(ch):
            rows[-1].append(("", fg, bg, attr.bold))
        i += 1
    return rows


def resolve_defaults(rows, width):
    """Fill None colors: fg = most common non-None fg, bg = most common bg."""
    from collections import Counter
    if not any(ch.strip() for row in rows for ch, *_ in row):
        raise SystemExit("blank capture - the TUI produced no output (check capture.sh)")
    fgs, bgs = Counter(), Counter()
    for row in rows:
        for ch, fg, bg, bold in row:
            if fg:
                fgs[fg] += 1
            if bg:
                bgs[bg] += 1
    dfg = fgs.most_common(1)[0][0] if fgs else (0xe2, 0xe8, 0xf0)
    dbg = bgs.most_common(1)[0][0] if bgs else (0x0f, 0x17, 0x2a)
    out = []
    for row in rows:
        cells = []
        for ch, fg, bg, bold in row:
            cells.append((ch, fg or dfg, bg or dbg, bold))
        cells += [(" ", dfg, dbg, False)] * (width - len(cells))
        out.append(cells[:width])
    return out


if __name__ == "__main__":
    text = open(sys.argv[1], encoding="utf-8").read()
    rows = resolve_defaults(parse(text), 125)
    for r, row in enumerate(rows):
        s = "".join(c[0] for c in row).rstrip()
        print(f"{r:02d}|{s}")
