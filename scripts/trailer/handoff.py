#!/usr/bin/env python3
"""Render the silent Agent Handoff motion demo from vector art and the app logos.

python3 scripts/trailer/handoff.py wide docs/video/agent-handoff.mp4
python3 scripts/trailer/handoff.py square ~/Videos/agent-handoff.mp4
Requires Pycairo, PyGObject with PangoCairo, Adwaita Sans/Mono, rsvg-convert and ffmpeg.
Use --still SECONDS with a PNG output to render a single frame.
"""

import argparse
import functools
import io
import math
import subprocess
from pathlib import Path

import cairo
import gi

gi.require_version("Pango", "1.0")
gi.require_version("PangoCairo", "1.0")
from gi.repository import Pango, PangoCairo

ROOT = Path(__file__).resolve().parents[2]
FPS, DURATION = 30, 28
TAU = math.tau
WHITE, MUTED, INK = "#F4F8F5", "#ABC1C6", "#081317"
MINT, BLUE, PEACH, GOLD = "#86F2C1", "#8BCFFF", "#FF9872", "#FFDC75"
BASE, PANEL, LINE = "#0A1017", "#151F29", "#344450"
AGENTS = ["Claude Code", "Codex", "OpenCode"]
ENDS = [0, 3.6, 7.2, 10.7, 15.5, 19.7, 25, DURATION]


def clamp(t):
    return max(0, min(t, 1))


def ease(t):
    t = clamp(t)
    return t * t * (3 - 2 * t)


def out(t):
    return 1 - (1 - clamp(t)) ** 4


def spring(t):
    t = clamp(t) - 1
    return 1 + 2.24 * t**3 + 1.24 * t**2


def mix(a, b, p):
    return a + p * (b - a)


@functools.cache
def rgb(col):
    return tuple(v / 255 for v in bytes.fromhex(col[1:]))


def color(col, alpha=1):
    c.set_source_rgba(*rgb(col), clamp(alpha))


def box(x, y, w, h, r, col, alpha=1, edge=None, line=2):
    r = min(w / 2, h / 2, r)
    c.new_sub_path()
    for a, b, i in [
        (x + w - r, y + r, -1),
        (x + w - r, y + h - r, 0),
        (x + r, y + h - r, 1),
        (x + r, y + r, 2),
    ]:
        c.arc(a, b, r, i * TAU / 4, (i + 1) * TAU / 4)
    c.close_path()
    color(col, alpha)
    c.fill_preserve()
    if edge:
        color(edge)
        c.set_line_width(line)
        c.stroke()
    else:
        c.new_path()


def stroke(col, size=2, alpha=1):
    color(col, alpha)
    c.set_line_width(size)
    c.stroke()


def path(points, col, size=0, alpha=1):
    c.move_to(*points[0])
    for p in points[1:]:
        c.line_to(*p)
    if size:
        stroke(col, size, alpha)
    else:
        c.close_path()
        color(col, alpha)
        c.fill()


def dot(x, y, r, col, alpha=1):
    c.arc(x, y, r, 0, TAU)
    color(col, alpha)
    c.fill()


def glow(x, y, r, col, amount):
    g = cairo.RadialGradient(x, y, 0, x, y, r)
    for d, a in [(0, amount), (0.42, amount * 0.48), (1, 0)]:
        g.add_color_stop_rgba(d, *rgb(col), a)
    c.set_source(g)
    c.rectangle(x - r, y - r, r * 2, r * 2)
    c.fill()


@functools.lru_cache(maxsize=512)
def text_art(s, size, weight, mono):
    # Keep vector outlines for zooms and align by the visible ink, not line height.
    ctx = cairo.Context(cairo.RecordingSurface(cairo.CONTENT_COLOR_ALPHA, None))
    layout = PangoCairo.create_layout(ctx)
    font = Pango.FontDescription()
    font.set_family("Adwaita Mono" if mono else "Adwaita Sans")
    font.set_absolute_size(size * Pango.SCALE)
    font.set_weight(Pango.Weight(weight))
    layout.set_font_description(font)
    layout.set_text(s, -1)
    PangoCairo.layout_path(ctx, layout)
    a, b, d, e = ctx.path_extents()
    return ctx.copy_path(), a, b, d - a, e - b


def text(s, x, y, size, col=WHITE, weight=700, align=0, mono=False, alpha=1, limit=3000):
    if not s or alpha <= 0:
        return
    shape, a, b, w, h = text_art(s, size, weight, mono)
    k = min(1, limit / max(1, w))
    c.save()
    c.translate(x, y)
    c.scale(k, k)
    c.translate(-a - w * align, -b - h / 2)
    c.append_path(shape)
    color(col, alpha)
    c.fill()
    c.restore()


def code(s, x, y, size=25, col=MUTED, align=0, **kw):
    text(s, x, y, size, col, 500, align, True, **kw)


def center(s, x, y, size, col=WHITE, **kw):
    text(s, x, y, size, col, align=0.5, **kw)


def zoom(x, y, k=1, angle=0):
    c.save()
    c.translate(x, y)
    c.rotate(angle)
    c.scale(max(0.0001, k), max(0.0001, k))


@functools.cache
def image(name):
    f = ROOT / "assets/logos" / name
    data = subprocess.check_output(["rsvg-convert", "-w", "384", "-h", "384", "-a", str(f)])
    return cairo.ImageSurface.create_from_png(io.BytesIO(data))


def logo(agent, x, y, size):
    s = image(["claude.svg", "openai-white.svg", "opencode-light.svg"][agent])
    zoom(x, y, size / max(s.get_width(), s.get_height()))
    c.set_source_surface(s, -s.get_width() / 2, -s.get_height() / 2)
    c.get_source().set_filter(cairo.FILTER_BEST)
    c.paint()
    c.restore()


def bolt(x, y, h):
    zoom(x, y, h / 640)
    path(
        [
            (x - 213, y - 320)
            for x, y in [(248, 0), (72, 352), (184, 352), (136, 640), (352, 256), (232, 256), (312, 0)]
        ],
        GOLD,
    )
    c.restore()


def mark(x, y, k=1):
    zoom(x, y, k)
    bolt(0, 0, 46)
    text("SUPER DESKTOP", 26, 0, 29, WHITE, 900)
    c.restore()


def make_bg():
    global c
    bg = cairo.ImageSurface(cairo.FORMAT_RGB24, W, 1080)
    c = cairo.Context(bg)
    color(BASE)
    c.paint()
    glow(W * 0.75, 480, 820, "#155256", 0.4)
    glow(40, 910, 760, "#1D3659", 0.38)
    for i in range(-1, W // 52 + 1):
        for j in range(22):
            dot(20 + i * 52, 20 + j * 52, 1.4, MUTED, 0.14)
    return bg


def ribbons(t, x, y, w, spread, alpha=1):
    # Vary the phase along a fan of smooth paths. Small lights follow each path.
    for i in range(-12, 13):
        a = i / 12
        dy = math.sin(0.85 * t + 0.22 * i) * spread * 0.34
        y1 = y + a * spread
        y2 = y + dy - a * spread * 0.48
        y3 = y - dy + a * spread * 0.25
        y4 = y - a * spread
        c.move_to(x, y1)
        c.curve_to(x + w * 0.35, y2, x + w * 0.65, y3, x + w, y4)
        stroke(BLUE if i < 0 else MINT, 1.55, (0.32 - abs(a) * 0.16) * alpha)
        p = (t * (0.32 + 0.04 * math.cos(i)) + 0.618 * i) % 1
        q = 1 - p
        dot(
            x + w * (3 * q * q * p * 0.35 + 3 * q * p * p * 0.65 + p**3),
            q**3 * y1 + 3 * q * q * p * y2 + 3 * q * p * p * y3 + p**3 * y4,
            2.8,
            MINT,
            0.84 * alpha,
        )


def paper(x, y, k, angle=0):
    zoom(x, y, k, angle)
    box(-65, -73, 130, 163, 14, INK, 0.38)
    path([(-58, -82), (22, -82), (62, -42), (62, 81), (-58, 81)], MINT)
    path([(22, -82), (22, -42), (62, -42)], "#319F80")
    for i, length in enumerate([44, 78, 60]):
        box(-36, -41 + i * 18, length, 6, 3, INK)
    code(".md", -38, 42, 36, INK)
    c.restore()


def token(agent, x, y, k, t):
    accent = PEACH if agent == 0 else BLUE
    zoom(x, y, k)
    glow(0, 0, 245, accent, 0.23)
    for i in [-1, 1]:
        start = t * 0.5 + i * math.pi / 2
        c.arc(0, 0, 130, start, start + 2.1)
        stroke(accent, 2, 0.65)
    box(-103, -103, 206, 206, 56, "#121F27", edge=accent, line=3)
    logo(agent, 0, 0, 129)
    c.restore()


def intro(t):
    cy = 678
    span = 323 if square else 485
    ribbons(t, -80, cy, W + 160, 160)
    for i in range(2):
        x = mid + (2 * i - 1) * span
        p = spring((t - 0.1 - i * 0.22) / 0.72)
        token(i, x, cy + 50 * (1 - p), 0.66 + 0.34 * p, t)
        center(AGENTS[i], x, cy + 186, 40, WHITE, alpha=out((t - 0.3) / 0.65))
    p = ease((t - 0.72) / 2.18)
    x = mid + (p - 0.5) * 2 * (span - 96)
    paper(x, cy - 68 * math.sin(p * math.pi), 0.91 * math.sin(p * math.pi) ** 0.6, 0.32 * math.sin(TAU * p))
    for i, (s, col) in enumerate([("Claude builds it.", WHITE), ("Codex reviews it.", MINT)]):
        k = out((t - 0.18 * i) / 0.66)
        center(
            s,
            mid,
            235 + i * 132 + (1 - k) * 45,
            116 if square else 132,
            col,
            weight=900,
            alpha=0.82 + 0.18 * k,
            limit=W - 96,
        )
    code("LINUX   /   ANDROID", mid, 969, 26, MINT, 0.5, alpha=out((t - 0.4) / 0.7))


def pointer(x, y, t, click):
    p = clamp((t - click) / 0.42)
    if 0 < p < 1:
        c.arc(x, y, 16 + 54 * out(p), 0, TAU)
        stroke(MINT, 5, 1 - p)
    zoom(x, y, 1 - 0.22 * math.exp(-(((t - click) / 0.093) ** 2)), -0.16)
    shape = [(0, 0), (2, 49), (14, 38), (24, 58), (34, 53), (24, 33), (41, 32), (0, 0)]
    path(shape, INK, 9)
    path(shape, WHITE)
    c.restore()


def panel(w, h):
    box(4, 20, w, h, 34, "#02070E", 0.46)
    box(0, 0, w, h, 32, PANEL, edge="#465966")
    box(26, 1, w - 52, 2, 1, WHITE, 0.12)


def head(agent, status):
    logo(agent, 54, 54, 48)
    text(AGENTS[agent], 100, 54, 36)
    dot(492, 54, 7, MINT)
    code(status, 513, 54, 22, MINT)
    path([(0, 105), (802, 105)], LINE)


def forward(x, y, k=1):
    zoom(x, y, k)
    box(-35, -34, 70, 68, 17, "#23463E", edge=MINT)
    path([(-17, 12), (-17, 3), (-12, -4), (-6, -6), (16, -6)], MINT, 5)
    path([(6, -16), (17, -6), (6, 5)], MINT, 5)
    c.restore()


def linux(t):
    panel(802, 520)
    head(0, "DONE")
    forward(737, 53, 1 + 0.08 * math.sin(5 * t))
    code("~/studio/settings", 44, 153, 27, MUTED)
    text("Show a spinner while saving.", 46, 222, 39, WHITE, 700, limit=708)
    box(44, 278, 715, 103, 16, INK)
    code("M", 68, 330, 32, GOLD)
    code("SaveButton.tsx", 115, 330, 31, WHITE)
    code("+14", 608, 330, 28, MINT)
    code("−3", 692, 330, 28, PEACH)
    k = out((t - 0.32) / 0.6)
    tick(66, 437, k)
    text("Added a loading state.", 103, 437, 34, MINT, alpha=k)
    p = ease((t - 1.08) / 1.16)
    if t > 1.8:
        box(485, 106, 288, 60, 13, MINT, out((t - 1.8) / 0.25))
        center("Agent Handoff", 629, 136, 28, INK, alpha=out((t - 1.8) / 0.25))
    pointer(mix(642, 739, p) - 53 * math.sin(p * math.pi), mix(426, 55, p), t, 2.78)


def tick(x, y, k):
    dot(x, y, 19, MINT, k)
    path([(x - 8, y), (x - 2, y + 6), (x + 9, y - 7)], INK, 4, k)


def picker(t):
    panel(802, 603)
    text("Agent Handoff", 40, 60, 43)
    code("FROM CLAUDE CODE", 760, 60, 23, MUTED, 1)
    path([(0, 112), (802, 112)], LINE)
    text("1   Choose an agent", 40, 164, 32, MINT)
    for i, (agent, yy, detail) in enumerate(
        [(0, 206, "+ New"), (1, 300, "+ New"), (1, 394, "Open #1"), (2, 488, "+ New")]
    ):
        p = out((t - 0.1 * i) / 0.55)
        x = (81 if i == 2 else 34) + (1 - p) * 100
        w = 768 - (81 if i == 2 else 34)
        hi = i == 2 and t > 1.72
        box(x, yy, w, 82, 16, "#214C42" if hi else "#0D171F", p, MINT if hi else LINE)
        logo(agent, x + 49, yy + 41, 42 * p)
        text(AGENTS[agent], x + 92, yy + 41, 33, WHITE, alpha=p)
        text(detail, x + w - 26, yy + 41, 29, MINT, align=1, alpha=p)
    p = ease((t - 0.69) / 1.37)
    pointer(mix(676, 616, p), mix(178, 435, p), t, 2.54)
    if t > 2.54:
        tick(132, 435, out((t - 2.54) / 0.25))


def review(t):
    panel(802, 615)
    logo(0, 56, 52, 42)
    text("Claude Code", 99, 52, 32)
    text("→", 334, 52, 42, MINT)
    logo(1, 423, 52, 44)
    text("Codex", 466, 52, 33)
    path([(0, 101), (802, 101)], LINE)
    text("2   Choose a task", 38, 145, 31, MINT)
    active = t >= 0.92
    for i, (s, x, w) in enumerate(
        [("Continue", 34, 221), ("Review", 265, 204), ("Second opinion", 479, 288)]
    ):
        hi = i == int(active)
        box(x, 185, w, 73, 16, MINT if hi else INK, edge=MINT if hi else LINE)
        center(s, x + w / 2, 221, 29, INK if hi else WHITE)
    text("3   Review and edit context", 38, 311, 31, MINT)
    box(34, 349, 734, 129, 15, INK, edge=LINE)
    code("handoff.md", 60, 384, 25, MUTED)
    code("M  SaveButton.tsx", 734, 384, 23, MINT, 1)
    msg = "Check for double clicks."
    n = int(clamp((t - 1.65) / 1.14) * len(msg))
    code(msg[:n], 60, 433, 33, WHITE)
    if t > 1.43 and t < 3.23:
        box(62 + 19.8 * n, 411, 3, 43, 1, MINT)
    sent = t > 4.12
    box(433, 511, 333, 74, 18, WHITE if sent else MINT)
    center("Sent" if sent else "Send handoff", 600, 548, 32, INK)
    p = ease((t - 0.97) / 0.55)
    q = ease((t - 2.95) / 0.83)
    x, y = mix(433, 260, p) + 452 * q, mix(232, 440, p) + 113 * q
    pointer(x, y, t, 0.92 if t < 2 else 4.08)


def result(t):
    panel(802, 500)
    head(1, "REVIEW")
    box(40, 143, 340, 68, 14, "#233740")
    paper(77, 177, 0.28)
    code("handoff.md", 111, 177, 28, MINT)
    p = out((t - 0.33) / 0.52)
    text("Double clicks can save twice.", 42, 277 + 25 * (1 - p), 43, WHITE, 900, alpha=p, limit=721)
    k = out((t - 0.84) / 0.55)
    text("Disable Save before the first await.", 43, 349 + (1 - k) * 24, 34, MUTED, 500, alpha=k, limit=710)
    path([(42, 398), (760, 398)], LINE)
    tick(62, 448, k)
    code("No files changed", 100, 448, 27, MINT, alpha=k)


def android(t):
    # The action sheet opens only after the press ring completes.
    box(0, 0, 456, 822, 64, "#040709", edge="#748394", line=4)
    box(10, 10, 436, 802, 57, "#101921", edge="#222E38")
    dot(228, 39, 10, "#030606")
    text("Sessions", 36, 109, 42)
    for j in range(4):
        box(367 + (j % 2) * 21, 90 + (j // 2) * 21, 16, 16, 4, MINT)
    code("DASHBOARD", 37, 182, 23, MUTED)
    for i, name in enumerate(AGENTS):
        y = 219 + i * 168
        box(26, y, 404, 152, 26, "#1B2B35", edge=MINT if i == 0 else LINE)
        logo(i, 72, y + 48, 43)
        text(name, 111, y + 48, 34)
        code("settings", 51, y + 109, 25, MUTED)
        code(["DONE", "IDLE", "WORKING"][i], 403, y + 109, 23, [MINT, MUTED, GOLD][i], 1)
    p = clamp((t - 0.44) / 1.23)
    if t < 1.9:
        dot(291, 321, 39, WHITE, 0.19)
        c.arc(291, 321, 39, -TAU / 4, TAU * (p - 0.25))
        stroke(MINT, 6)
    else:
        k = out((t - 1.9) / 0.48)
        box(10, 10, 436, 802, 57, "#010608", k * 0.58)
        c.save()
        c.rectangle(15, 100, 426, 675)
        c.clip()
        y = 424 + 358 * (1 - k)
        box(15, y, 426, 803 - y, 44, PANEL)
        box(186, y + 17, 84, 6, 3, LINE)
        text("Claude Code", 41, y + 68, 34)
        for i, label in enumerate(
            ["Pin to top", "Hand off to another agent…", "Send prompt", "Prompt Queue"]
        ):
            yy = y + 133 + i * 63
            hi = i == 1
            if hi:
                box(29, yy - 29, 398, 58, 14, MINT)
            text(label, 47, yy, 27, INK if hi else MUTED, limit=365)
        if 2.83 < t < 3.6:
            dot(349, y + 198, 35, INK, 0.19)
        c.restore()
    if t >= 3.6:
        k = out((t - 3.6) / 0.36)
        zoom(228, 413, 0.92 + 0.08 * k)
        box(-217, -354, 434, 708, 35, "#101A20", edge=LINE)
        text("Agent Handoff", -188, -298, 37)
        for i, name in enumerate(["1   Choose an agent", "2   Choose a task", "3   Edit context"]):
            yy = -206 + i * 154
            text(name, -186, yy, 26, MINT)
            box(-187, yy + 34, 374, 76, 18, PANEL, edge=LINE)
            if not i:
                logo(1, -147, yy + 72, 36)
            center(["Codex", "Review", "Check double clicks."][i], 0, yy + 72, 28)
        box(-188, 246, 376, 76, 20, MINT)
        center("Send handoff", 0, 284, 29, INK)
        c.restore()
    box(160, 785, 136, 6, 3, WHITE, 0.7)


def ending(t):
    ribbons(t, -100, 510, W + 200, 430, 0.56)
    glow(mid, 316, 360, MINT, 0.16)
    s = spring(t / 0.75)
    bolt(mid, 292, 197 * s)
    k = out((t - 0.05) / 0.67)
    center(
        "SUPER DESKTOP", mid, 521 + 80 * (1 - k), 116 if square else 148, weight=900, alpha=k, limit=W - 85
    )
    center("Agent Handoff", mid, 666, 74, MINT, alpha=out((t - 0.21) / 0.65))
    code(
        "superdesktop.dmytrogladkyi.com", mid, 842, 35, WHITE, 0.5, alpha=out((t - 0.42) / 0.55), limit=W - 96
    )


# The short line lengths leave room for the product even on a square feed.
COPY = [
    ("LINUX", "Open", "Handoff.", "Use the arrow on the agent card."),
    ("RECIPIENT", "Pick an", "agent.", "Same icons and order as your top bar."),
    ("CONTEXT", "Ask for", "a review.", "Edit the brief before you send it."),
    ("RESULT", "Codex finds", "a bug.", "Claude’s session stays open."),
    ("ANDROID", "Away from", "your desk?", "Hold an agent card on the dashboard."),
]
PANELS = [(linux, 802, 520), (picker, 802, 603), (review, 802, 615), (result, 802, 500), (android, 456, 822)]


def page(i, t):
    if i == 0:
        intro(t)
        return
    if i == 6:
        ending(t)
        return
    tag, line1, line2, hint = COPY[i - 1]
    draw, w, h = PANELS[i - 1]
    phone = i == 5
    stacked = square and not phone
    x = mid if stacked else (70 if not square else 49)
    y = 232 if stacked else 438
    size = 92 if stacked else (84 if square else 113)
    align = 0.5 if stacked else 0
    xpos = mid if stacked else (790 if square else 1390)
    ypos = 672 if stacked else 551
    k = 1 if square else (1.03 if phone else 1.12)
    if phone and square:
        k = 0.91
    ribbons(t, -200, ypos, W + 400, 345, 0.26)
    glow(xpos, ypos, 490, BLUE if i in [2, 4] else MINT, 0.115)
    label = f"0{i}  /  {tag}"
    code(label, x, 148 if stacked else 314, 25 if stacked else 27, MINT, align, alpha=out(t / 0.36))
    if stacked:
        a = out(t / 0.49)
        center(line1 + " " + line2, mid, y + (1 - a) * 42, size, weight=900, alpha=a, limit=984)
        center(hint, mid, 321, 35, MUTED, weight=500, alpha=out((t - 0.13) / 0.46), limit=940)
    else:
        for idx, line in enumerate([line1, line2]):
            a = out((t - 0.08 * idx) / 0.53)
            text(
                line,
                x - (1 - a) * 74,
                y + idx * size * 1.04,
                size,
                WHITE if not idx else MINT,
                900,
                alpha=a,
                limit=483 if square else 764,
            )
        if phone and t >= 1.95:
            hint = "Tap “Hand off to another agent”." if t < 3.62 else "Review the brief and send it."
        if phone and square:
            lines = (
                ["Hold an agent card", "on the dashboard."]
                if t < 1.95
                else (
                    ["Tap “Hand off to", "another agent”."]
                    if t < 3.62
                    else ["Review the brief", "and send it."]
                )
            )
        else:
            lines = [hint]
        for n, s in enumerate(lines):
            text(
                s, x, 681 + 51 * n, 39, MUTED, 500, alpha=out((t - 0.14) / 0.5), limit=464 if square else 773
            )
    ent = out(t / 0.55)
    zoom(
        xpos + (1 - ent) * 140,
        ypos + (1 - ent) * 52,
        k * (0.94 + 0.06 * ent + 0.018 * ease(t / 4)),
        0.035 * (1 - ent),
    )
    c.translate(-w / 2, -h / 2)
    draw(t)
    c.restore()


def frame(t):
    global c
    surface = cairo.ImageSurface(cairo.FORMAT_RGB24, W, 1080)
    c = cairo.Context(surface)
    c.set_line_cap(cairo.LINE_CAP_ROUND)
    c.set_line_join(cairo.LINE_JOIN_ROUND)
    c.set_source_surface(background)
    c.paint()
    i = max(j for j, v in enumerate(ENDS[:-1]) if t >= v)
    page(i, t - ENDS[i])
    if i < 6:
        mark(60, 65)
        code("AGENT HANDOFF", W - 49, 65, 24, MINT, 1)
        for j in range(6):
            tw = (W - 110) / 6
            x = 55 + j * tw
            box(x, 1030, tw - 10, 4, 2, LINE)
            p = clamp((t - ENDS[j]) / (ENDS[j + 1] - ENDS[j]))
            if p:
                box(x, 1030, (tw - 10) * p, 4, 2, MINT)
    # Staggered ribbons conceal the edit. At Send, the document rides the wipe.
    for j, cut in enumerate(ENDS[1:-1], 1):
        d = t - cut
        duration = 1.2 if j == 4 else 0.66
        if abs(d) >= duration / 2:
            continue
        p = clamp(0.5 + d / duration)
        for n, col in enumerate([MINT, "#123D3A", "#0B1820"]):
            l = (p - 0.50) * 3.75 * W - (0.37 + n * 0.15) * W
            r = (p - 0.50) * 3.75 * W + (1.34 - n * 0.15) * W
            path([(l + 145, 0), (r + 145, 0), (r - 145, 1080), (l - 145, 1080)], col)
        if j == 4:
            x = mix(-210, W + 210, ease(p))
            ribbons(t, -42, 540, W + 84, 168, math.sin(math.pi * p) ** 3)
            paper(x, 509 - 54 * math.sin(p * math.pi), 1.89, 0.55 * math.sin(TAU * p))
            center("handoff.md", x, 721, 46, MINT, alpha=math.sin(math.pi * p) ** 2)
    return surface


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("format", choices=["wide", "square"])
    parser.add_argument("output", type=Path)
    parser.add_argument("--still", type=float)
    parser.add_argument("--proof", action="store_true")
    args = parser.parse_args()
    square = args.format == "square"
    W = 1080 if square else 1920
    mid = W / 2
    background = make_bg()
    if args.still is not None:
        frame(args.still).write_to_png(str(args.output))
    elif args.proof:
        args.output.mkdir(exist_ok=True, parents=True)
        for j, t in enumerate([1.8, 6.2, 9.6, 14.4, 15.5, 17.9, 20.9, 22.5, 24, 26.6]):
            frame(t).write_to_png(str(args.output / f"{args.format}-{j}.png"))
    else:
        cmd = [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "bgr0",
            "-video_size",
            f"{W}x1080",
            "-framerate",
            str(FPS),
            "-i",
            "-",
            "-an",
            "-vf",
            "scale=out_color_matrix=bt709,format=yuv420p",
            "-colorspace",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_primaries",
            "bt709",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-threads",
            "8",
            "-crf",
            "16" if square else "18",
            "-movflags",
            "+faststart",
            "-metadata",
            "title=Agent Handoff | SUPER DESKTOP",
            str(args.output),
        ]
        with subprocess.Popen(cmd, stdin=subprocess.PIPE) as proc:
            for f in range(FPS * DURATION):
                picture = frame(f / FPS)
                proc.stdin.write(picture.get_data())
            proc.stdin.close()
            if proc.wait():
                raise SystemExit("ffmpeg failed")
