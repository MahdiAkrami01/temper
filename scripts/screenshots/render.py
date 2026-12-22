#!/usr/bin/env python3
"""Render a parsed cell grid to a PNG that looks like a terminal screenshot."""
import os

from PIL import Image, ImageDraw, ImageFont

CW, CH = 10, 18

# Primary terminal font: Iosevka Nerd Font Mono (covers nearly every icon the
# TUI uses). Search order: explicit env override, per-user install, system install.
_FONT_DIRS = [
    os.environ.get("TEMPER_SHOT_FONT_DIR", ""),
    os.path.expanduser("~/.local/share/fonts/Iosevka"),
    "/usr/share/fonts/truetype/iosevka",
    "/usr/local/share/fonts/iosevka",
]
PRIMARY = None
for _d in _FONT_DIRS:
    if _d and os.path.exists(os.path.join(_d, "IosevkaNerdFontMono-Regular.ttf")):
        PRIMARY = (os.path.join(_d, "IosevkaNerdFontMono-Regular.ttf"),
                   os.path.join(_d, "IosevkaNerdFontMono-Bold.ttf"))
        break
if PRIMARY is None:
    raise SystemExit("IosevkaNerdFontMono-Regular.ttf not found - set TEMPER_SHOT_FONT_DIR")

# Fallback fonts for the few glyphs the primary font lacks (e.g. '✎').
_FALLBACK_CANDIDATES = [
    "/usr/share/fonts/gdouros-symbola/Symbola.ttf",
    "/usr/share/fonts/truetype/symbola/Symbola.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
]
FALLBACKS = [p for p in _FALLBACK_CANDIDATES if os.path.exists(p)]

# box drawing geometry: arms (left, right, up, down)
ARMS = {
    "─": (1, 1, 0, 0), "│": (0, 0, 1, 1),
    "┌": (0, 1, 0, 1), "┐": (1, 0, 0, 1), "└": (0, 1, 1, 0), "┘": (1, 0, 1, 0),
    "├": (0, 1, 1, 1), "┤": (1, 0, 1, 1), "┬": (1, 1, 0, 1), "┴": (1, 1, 1, 0),
    "┼": (1, 1, 1, 1),
}
BLOCKS = {"█": (0, 0, 10, 18)}


def pick_size(regular, target_w=CW, max_h=CH):
    best = 10
    for size in range(10, 26):
        f = ImageFont.truetype(regular, size)
        adv = f.getlength("M")
        asc, desc = f.getmetrics()
        if adv <= target_w and asc + desc <= max_h + 2:
            best = size
    return best


class Renderer:
    def __init__(self, size=None):
        self.size = size or pick_size(PRIMARY[0])
        self.font = ImageFont.truetype(PRIMARY[0], self.size)
        self.bold = ImageFont.truetype(PRIMARY[1], self.size)
        self.fallbacks = [ImageFont.truetype(p, self.size) for p in FALLBACKS]
        asc, desc = self.font.getmetrics()
        self.ascent, self.descent = asc, desc
        block = asc + desc
        self.top = max(0, (CH - block) // 2)
        self.baseline = self.top + asc
        self._notdef = self._render(self.font, "\U0010FFFF")
        self._notdef_bold = self._render(self.bold, "\U0010FFFF")
        self._fallback_notdef = [self._render(f, "\U0010FFFF") for f in self.fallbacks]
        self._cache = {}

    @staticmethod
    def _render(font, ch):
        img = Image.new("L", (CW, CH), 0)
        ImageDraw.Draw(img).text((0, 0), ch, font=font, fill=255)
        return img.tobytes()

    def font_for(self, ch, bold=False):
        key = ("font", ch, bold)
        if key in self._cache:
            return self._cache[key]
        primary = self.bold if bold else self.font
        notdef = self._notdef_bold if bold else self._notdef
        chosen = primary
        if self._render(primary, ch) == notdef:
            for f, fallback_notdef in zip(self.fallbacks, self._fallback_notdef):
                if self._render(f, ch) != fallback_notdef:
                    chosen = f
                    break
        self._cache[key] = chosen
        return chosen

    def draw(self, rows, base_bg, cols=125):
        W, H = cols * CW, len(rows) * CH
        img = Image.new("RGB", (W, H), base_bg)
        d = ImageDraw.Draw(img)
        for r, row in enumerate(rows):
            y = r * CH
            for c, (ch, fg, bg, bold) in enumerate(row):
                x = c * CW
                if bg != base_bg:
                    d.rectangle([x, y, x + CW - 1, y + CH - 1], fill=bg)
                if not ch.strip():
                    continue
                if ch in ARMS:
                    L, R, U, D = ARMS[ch]
                    if L and R:
                        d.rectangle([x, y + 8, x + 9, y + 9], fill=fg)
                    elif R:
                        d.rectangle([x + 4, y + 8, x + 9, y + 9], fill=fg)
                    elif L:
                        d.rectangle([x, y + 8, x + 4, y + 9], fill=fg)
                    if U and D:
                        d.rectangle([x + 4, y, x + 5, y + 17], fill=fg)
                    elif U:
                        d.rectangle([x + 4, y, x + 5, y + 9], fill=fg)
                    elif D:
                        d.rectangle([x + 4, y + 8, x + 5, y + 17], fill=fg)
                    continue
                if ch in BLOCKS:
                    x0, y0, x1, y1 = BLOCKS[ch]
                    d.rectangle([x + x0, y + y0, x + x1 - 1, y + y1 - 1], fill=fg)
                    continue
                font = self.font_for(ch, bold)
                adv = font.getlength(ch)
                gx = x + (CW - adv) / 2
                d.text((gx, y + self.baseline), ch, font=font, fill=fg, anchor="ls")
        return img
