#!/usr/bin/env python3
"""Render the silent Code Graph MCP motion-graphics tweet trailer (28s).

Shows what Code Graph does, how it indexes source code locally on the user's
machine, how it saves tokens, and how users control it across desktop & mobile.

python3 scripts/trailer/code_graph.py wide ~/SynologyDrive/GameDevFiles/super-desktop/code-graph.mp4
python3 scripts/trailer/code_graph.py square ~/SynologyDrive/GameDevFiles/super-desktop/code-graph-square.mp4
Requires Pycairo, PyGObject with PangoCairo, Adwaita Sans/Mono, rsvg-convert and ffmpeg.
Use --still SECONDS with a PNG output to render a single frame, or --proof DIR for keyframes.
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

WHITE, MUTED, SUBTLE, INK = "#F4F8F5", "#9FB4BC", "#6B808A", "#081317"
MINT, BLUE, PEACH, GOLD, RED = "#86F2C1", "#8BCFFF", "#FF9872", "#FFDC75", "#F08A8A"
BASE, PANEL, PANEL_2, LINE = "#0A1017", "#131C26", "#1A2531", "#31424F"

ENDS = [0.0, 4.2, 9.4, 14.6, 19.8, 24.4, float(DURATION)]
LOGO_FILES = ["claude.svg", "openai-white.svg", "opencode-light.svg", "antigravity.svg"]
LOGO_NAMES = ["Claude Code", "Codex", "OpenCode", "Antigravity"]
LOGO_COLORS = [PEACH, BLUE, MINT, GOLD]

W = 1920
mid = W / 2
square = False
c = None
background = None


def clamp(t):
    return max(0.0, min(t, 1.0))


def ease(t):
    t = clamp(t)
    return t * t * (3.0 - 2.0 * t)


def out(t):
    return 1.0 - (1.0 - clamp(t)) ** 4


def spring(t):
    t = clamp(t) - 1.0
    return 1.0 + 2.24 * t**3 + 1.24 * t**2


def mix(a, b, p):
    return a + p * (b - a)


@functools.cache
def rgb(col):
    return tuple(v / 255.0 for v in bytes.fromhex(col[1:]))


def color(col, alpha=1.0):
    c.set_source_rgba(*rgb(col), clamp(alpha))


def box(x, y, w, h, r, col, alpha=1.0, edge=None, line=2.0, edge_alpha=1.0):
    r = min(w / 2.0, h / 2.0, r)
    c.new_sub_path()
    for a, b, i in [
        (x + w - r, y + r, -1),
        (x + w - r, y + h - r, 0),
        (x + r, y + h - r, 1),
        (x + r, y + r, 2),
    ]:
        c.arc(a, b, r, i * TAU / 4.0, (i + 1) * TAU / 4.0)
    c.close_path()
    color(col, alpha)
    c.fill_preserve()
    if edge:
        color(edge, edge_alpha)
        c.set_line_width(line)
        c.stroke()
    else:
        c.new_path()


def stroke(col, size=2.0, alpha=1.0):
    color(col, alpha)
    c.set_line_width(size)
    c.stroke()


def path(points, col, size=0, alpha=1.0):
    c.move_to(*points[0])
    for p in points[1:]:
        c.line_to(*p)
    if size:
        stroke(col, size, alpha)
    else:
        c.close_path()
        color(col, alpha)
        c.fill()


def dot(x, y, r, col, alpha=1.0):
    c.arc(x, y, r, 0, TAU)
    color(col, alpha)
    c.fill()


def glow(x, y, r, col, amount):
    g = cairo.RadialGradient(x, y, 0, x, y, r)
    for d, a in [(0, amount), (0.42, amount * 0.45), (1, 0)]:
        g.add_color_stop_rgba(d, *rgb(col), a)
    c.set_source(g)
    c.rectangle(x - r, y - r, r * 2, r * 2)
    c.fill()


@functools.lru_cache(maxsize=768)
def text_art(s, size, weight, mono):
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


def text(s, x, y, size, col=WHITE, weight=700, align=0.0, mono=False, alpha=1.0, limit=3000):
    if not s or alpha <= 0:
        return
    shape, a, b, w, h = text_art(s, size, weight, mono)
    k = min(1.0, limit / max(1.0, w))
    c.save()
    c.translate(x, y)
    c.scale(k, k)
    c.translate(-a - w * align, -b - h / 2.0)
    c.append_path(shape)
    color(col, alpha)
    c.fill()
    c.restore()


def code(s, x, y, size=24, col=MUTED, align=0.0, weight=500, **kw):
    text(s, x, y, size, col, weight, align, True, **kw)


def center(s, x, y, size, col=WHITE, weight=700, mono=False, **kw):
    text(s, x, y, size, col, weight, 0.5, mono, **kw)


def zoom(x, y, k=1.0, angle=0.0):
    c.save()
    c.translate(x, y)
    c.rotate(angle)
    c.scale(max(0.0001, k), max(0.0001, k))


@functools.cache
def image(name):
    f = ROOT / "assets/logos" / name
    data = subprocess.check_output(["rsvg-convert", "-w", "256", "-h", "256", "-a", str(f)])
    return cairo.ImageSurface.create_from_png(io.BytesIO(data))


def logo(idx, x, y, size):
    s = image(LOGO_FILES[idx])
    zoom(x, y, size / max(s.get_width(), s.get_height()))
    c.set_source_surface(s, -s.get_width() / 2.0, -s.get_height() / 2.0)
    c.get_source().set_filter(cairo.FILTER_BILINEAR)
    c.paint()
    c.restore()


def bolt(x, y, h):
    zoom(x, y, h / 640.0)
    path(
        [
            (px - 213, py - 320)
            for px, py in [(248, 0), (72, 352), (184, 352), (136, 640), (352, 256), (232, 256), (312, 0)]
        ],
        GOLD,
    )
    c.restore()


def mark(x, y, k=1.0):
    zoom(x, y, k)
    bolt(0, 0, 44)
    text("SUPER DESKTOP", 26, 0, 27, WHITE, 900)
    c.restore()


def make_bg():
    global c
    bg = cairo.ImageSurface(cairo.FORMAT_RGB24, W, 1080)
    c = cairo.Context(bg)
    color(BASE)
    c.paint()
    glow(W * 0.76, 460, 820, "#14504E", 0.42)
    glow(W * 0.10, 920, 760, "#1B3557", 0.36)
    for i in range(-1, W // 52 + 1):
        for j in range(22):
            dot(20 + i * 52, 20 + j * 52, 1.35, MUTED, 0.13)
    return bg


def ribbons(t, x, y, w, spread, alpha=1.0):
    for i in range(-10, 11):
        a = i / 10.0
        dy = math.sin(0.9 * t + 0.24 * i) * spread * 0.32
        y1 = y + a * spread
        y2 = y + dy - a * spread * 0.45
        y3 = y - dy + a * spread * 0.24
        y4 = y - a * spread
        c.move_to(x, y1)
        c.curve_to(x + w * 0.35, y2, x + w * 0.65, y3, x + w, y4)
        stroke(BLUE if i < 0 else MINT, 1.5, (0.28 - abs(a) * 0.14) * alpha)
        p = (t * (0.30 + 0.04 * math.cos(i)) + 0.618 * i) % 1.0
        q = 1.0 - p
        dot(
            x + w * (3 * q * q * p * 0.35 + 3 * q * p * p * 0.65 + p**3),
            q**3 * y1 + 3 * q * q * p * y2 + 3 * q * p * p * y3 + p**3 * y4,
            2.6,
            MINT,
            0.80 * alpha,
        )


def panel(w, h, r=28):
    box(4, 18, w, h, r + 2, "#02070E", 0.48)
    box(0, 0, w, h, r, PANEL, edge="#425563", line=2.0)
    box(24, 1, w - 48, 2, 1, WHITE, 0.12)


def pill(x, y, w, h, label, col, fill_alpha=0.14, size=18, mono=True, edge_alpha=0.75, alpha=1.0):
    box(x, y, w, h, h / 2.0, col, fill_alpha * alpha, edge=col, line=1.8, edge_alpha=edge_alpha * alpha)
    center(label, x + w / 2.0, y + h / 2.0, size, col, weight=700, mono=mono, alpha=alpha, limit=w - 18)


def pointer(x, y, t, click):
    p = clamp((t - click) / 0.45)
    if 0 < p < 1:
        c.arc(x, y, 14 + 52 * out(p), 0, TAU)
        stroke(MINT, 4.5, 1.0 - p)
    zoom(x, y, 1.0 - 0.22 * math.exp(-(((t - click) / 0.09) ** 2)), -0.15)
    shape = [(0, 0), (2, 46), (13, 36), (22, 55), (32, 50), (23, 31), (39, 30), (0, 0)]
    path(shape, INK, 8)
    path(shape, WHITE)
    c.restore()


def fmt_int(n):
    return f"{int(round(n)):,}"


def editorial(eyebrow, title_lines, desc_lines, t, w_limit):
    x = 72 if square else 86
    y_top = 132 if square else 306
    code(eyebrow, x, y_top, 18 if square else 22, MINT, weight=700, alpha=out(t / 0.45), limit=w_limit)
    size_h = 56 if square else 72
    step_h = 64 if square else 84
    for idx, line in enumerate(title_lines):
        p = out((t - 0.07 * idx) / 0.55)
        col = MINT if idx == len(title_lines) - 1 and len(title_lines) > 1 else WHITE
        text(
            line,
            x,
            y_top + (50 if square else 62) + idx * step_h + (1.0 - p) * 26,
            size_h,
            col,
            900,
            alpha=p,
            limit=w_limit,
        )
    y_desc = y_top + (50 if square else 62) + len(title_lines) * step_h + (16 if square else 28)
    for idx, line in enumerate(desc_lines):
        p = out((t - 0.16 - 0.06 * idx) / 0.52)
        text(
            line,
            x,
            y_desc + idx * (32 if square else 44),
            24 if square else 29,
            MUTED,
            500,
            alpha=p,
            limit=w_limit,
        )


def stage(draw, w, h, t):
    if square:
        k = min(936.0 / w, 515.0 / h)
        xpos, ypos = mid, 716
    else:
        k = min(980.0 / w, 720.0 / h)
        xpos, ypos = 1352, 540
    ent = out(t / 0.58)
    zoom(
        xpos + (1.0 - ent) * 90,
        ypos + (1.0 - ent) * 34,
        k * (0.94 + 0.06 * ent + 0.015 * ease(t / 4.2)),
        0.022 * (1.0 - ent),
    )
    c.translate(-w / 2.0, -h / 2.0)
    draw(t)
    c.restore()


# ---------------------------------------------------------------------------
# Scene 0 (0.0 - 4.2s): What It Does — User Prompt Before vs. After
# ---------------------------------------------------------------------------
def scene_what_it_does(t):
    cy = 678 if square else 646
    ribbons(t, -60, cy, W + 120, 130, 0.72)

    for i, (s, col) in enumerate([("Your AI agent reads too much.", WHITE), ("Give it a Code Graph.", MINT)]):
        p = out((t - 0.10 * i) / 0.55)
        center(
            s,
            mid,
            (172 if square else 176) + i * (76 if square else 94) + (1.0 - p) * 28,
            66 if square else 92,
            col,
            weight=900,
            alpha=0.85 + 0.15 * p,
            limit=W - 104,
        )

    # User prompt pill
    pw = 780 if square else 860
    pp = out((t - 0.22) / 0.45)
    box(mid - pw / 2.0, (318 if square else 356), pw, 48, 24, PANEL_2, edge=LINE, line=1.8, alpha=pp)
    center(
        'Prompt: "Add rate limiting to the auth handler"',
        mid,
        (342 if square else 380),
        20 if square else 23,
        WHITE,
        600,
        mono=True,
        alpha=pp,
        limit=pw - 44,
    )

    cw = 900 if square else 1320
    ch = 358 if square else 354
    x0 = mid - cw / 2.0
    y0 = 408 if square else 446
    gap = 36
    card_w = (cw - gap) / 2.0

    # Left card: WITHOUT CODE GRAPH
    p_l = out((t - 0.25) / 0.5)
    c.save()
    c.translate(x0, y0 + (1.0 - p_l) * 30)
    panel(card_w, ch, 26)
    pill(24, 22, 236 if square else 274, 34, "WITHOUT CODE GRAPH", RED, 0.14, 14 if square else 15, alpha=p_l)
    cnt_old = 19400 * ease((t - 0.35) / 1.35)
    text(f"{fmt_int(cnt_old)} tokens", 24, 96, 36 if square else 48, RED, 900, mono=True, alpha=p_l, limit=card_w - 48)
    text("5 full files read into context", 24, 138, 17 if square else 20, MUTED, 500, alpha=p_l, limit=card_w - 48)
    files = [
        ("auth.rs", "820 L"),
        ("routes.rs", "640 L"),
        ("config.rs", "490 L"),
        ("db.rs", "710 L"),
        ("tests.rs", "580 L"),
    ]
    for r_i, (fname, flines) in enumerate(files):
        fp = out((t - 0.38 - r_i * 0.08) / 0.38)
        ry = 166 + r_i * 34
        box(24, ry, card_w - 48, 28, 7, BASE, edge=RED, line=1.0, edge_alpha=0.35, alpha=fp)
        code(fname, 36, ry + 14, 14 if square else 16, WHITE, alpha=fp)
        code(flines, card_w - 36, ry + 14, 14 if square else 15, RED, align=1.0, alpha=fp)
    c.restore()

    # Right card: WITH CODE GRAPH MCP
    p_r = out((t - 0.38) / 0.5)
    c.save()
    c.translate(x0 + card_w + gap, y0 + (1.0 - p_r) * 30)
    glow(card_w / 2.0, ch / 2.0, 290, MINT, 0.16 * p_r)
    panel(card_w, ch, 26)
    pill(24, 22, 232 if square else 268, 34, "WITH CODE GRAPH MCP", MINT, 0.16, 14 if square else 15, alpha=p_r)
    cnt_new = 1920 * ease((t - 0.52) / 1.05)
    text(f"{fmt_int(cnt_new)} tokens", 24, 96, 36 if square else 48, MINT, 900, mono=True, alpha=p_r, limit=card_w - 48)
    text("exact slice + callers returned", 24, 138, 17 if square else 20, MUTED, 500, alpha=p_r, limit=card_w - 48)

    box(24, 168, card_w - 48, 120, 12, BASE, edge=MINT, line=1.6, edge_alpha=0.72, alpha=p_r)
    code('code_explore("auth handler")', 38, 196, 15 if square else 18, MINT, weight=700, alpha=p_r, limit=card_w - 76)
    code("→ auth.rs:L142-L186  (45 L)", 38, 228, 14 if square else 17, WHITE, alpha=p_r, limit=card_w - 76)
    code("→ callers: routes.rs:88, tests.rs:14", 38, 258, 13 if square else 16, MUTED, alpha=p_r, limit=card_w - 76)
    code("1 tool call · 0 wasted reads", 24, 316, 15 if square else 18, MINT, alpha=out((t - 1.1) / 0.45), limit=card_w - 48)
    c.restore()

    # Clean centered springing badge below both cards
    sp = spring((t - 1.25) / 0.55)
    if sp > 0.02:
        bw = 520 if square else 580
        zoom(mid, y0 + ch + 58, sp)
        glow(0, 0, 200, MINT, 0.25)
        box(-bw / 2.0, -28, bw, 56, 28, "#0F2B24", edge=MINT, line=3.0)
        center("90% LESS CONTEXT ON ONE QUESTION", 0, 0, 21 if square else 23, MINT, 900, mono=True, limit=bw - 36)
        c.restore()

    code(
        "BUILT INTO SUPER DESKTOP   /   NATIVE RUST   /   100% LOCAL",
        mid,
        952 if square else 946,
        20 if square else 23,
        MINT,
        0.5,
        alpha=out((t - 0.45) / 0.55),
        limit=W - 100,
    )


# ---------------------------------------------------------------------------
# Scene 1 (4.2 - 9.4s): How It Indexes Your Source Code (User-Side Pipeline)
# ---------------------------------------------------------------------------
def draw_indexing_stage(t):
    w, h = 920, 620
    panel(w, h, 30)
    code("HOW INDEXING WORKS  ·  ON YOUR MACHINE", 34, 40, 18, MINT, weight=700)
    pill(w - 234, 22, 200, 34, "NO DAEMON · 4.1 ms", MINT, 0.14, 14)
    box(24, 72, w - 48, 2, 1, LINE)

    # Column headers
    code("1. YOUR REPO", 162, 108, 16, MUTED, align=0.5, weight=700)
    code("2. RUST PARSER", 460, 108, 16, MINT, align=0.5, weight=700)
    code("3. LOCAL SQLITE", 756, 108, 16, BLUE, align=0.5, weight=700)

    # Animated connection arrows
    # auth.rs (modified) -> Rust Parser
    p_in = ease((t - 0.45) / 0.5)
    if p_in > 0:
        c.move_to(290, 178)
        c.line_to(mix(290, 346, p_in), mix(178, 286, p_in))
        stroke(MINT, 3.0, 0.72)
        if t > 0.75:
            fp = ((t - 0.75) * 0.95) % 1.0
            dot(mix(290, 346, fp), mix(178, 286, fp), 5.5, MINT, 0.95)

    # Rust Parser -> Local SQLite
    p_out = ease((t - 0.95) / 0.5)
    if p_out > 0:
        c.move_to(574, 286)
        c.line_to(mix(574, 628, p_out), 286)
        stroke(BLUE, 3.0, 0.78)
        if t > 1.2:
            fp = ((t - 1.2) * 0.95) % 1.0
            dot(mix(574, 628, fp), 286, 5.5, MINT, 0.95)

    # Column 1: Repo files
    repo_files = [
        ("auth.rs", "MODIFIED", MINT, 140, "re-indexed now"),
        ("Player.gd", "CACHED", MUTED, 240, "unchanged (skipped)"),
        ("Combat.cs", "CACHED", MUTED, 340, "unchanged (skipped)"),
        (".env / id_rsa", "SKIPPED", RED, 440, "dotfile / O_NOFOLLOW"),
    ]
    for i, (fname, badge, col, fy, sub) in enumerate(repo_files):
        fp = out((t - 0.15 - i * 0.09) / 0.42)
        box(34, fy, 256, 78, 14, PANEL_2 if i == 0 else BASE, edge=col, line=2.0 if i == 0 else 1.2, edge_alpha=0.85 if i == 0 else 0.45, alpha=fp)
        code(fname, 50, fy + 26, 17, WHITE if i != 3 else RED, weight=700, alpha=fp, limit=138)
        pill(184, fy + 14, 92, 24, badge, col, 0.16, 11, alpha=fp)
        code(sub, 50, fy + 54, 13, col if i in (0, 3) else SUBTLE, alpha=fp, limit=224)

    # Column 2: Rust Parser card
    cp = spring((t - 0.35) / 0.55)
    if cp > 0.02:
        zoom(460, 294, cp)
        glow(0, 0, 150, MINT, 0.18)
        box(-112, -138, 224, 276, 24, PANEL_2, edge=MINT, line=2.5)
        # Spinning sync ring
        c.arc(0, -82, 26, t * 2.4, t * 2.4 + 4.4)
        stroke(MINT, 4.0, 0.9)
        dot(0, -82, 6, MINT)
        center("auto-sync", 0, -34, 17, WHITE, 800, mono=True)
        for j, (step, scol) in enumerate([
            ("mtime_ns + size", BLUE),
            ("symbols + calls", MINT),
            ("secret redaction", GOLD),
            ("scene / prefab IDs", PEACH),
        ]):
            box(-94, 0 + j * 30, 188, 24, 6, BASE, edge=scol, line=1.0, edge_alpha=0.5)
            center(step, 0, 12 + j * 30, 12, scol, 700, mono=True, limit=172)
        c.restore()

    # Column 3: Local SQLite FTS5 DB
    dp = out((t - 0.55) / 0.5)
    c.save()
    c.translate(630, 142)
    box(0, 0, 256, 376, 20, BASE, edge=BLUE, line=2.2, edge_alpha=0.75, alpha=dp)
    pill(18, 18, 220, 30, "index.sqlite · 0600", BLUE, 0.14, 13, alpha=dp)
    stats = [
        ("FILES", fmt_int(412 * ease((t - 0.7) / 1.0)), WHITE),
        ("SYMBOLS", fmt_int(4820 * ease((t - 0.8) / 1.1)), MINT),
        ("EDGES", fmt_int(11340 * ease((t - 0.9) / 1.2)), BLUE),
    ]
    for s_i, (lbl, val, col) in enumerate(stats):
        sy = 72 + s_i * 76
        box(18, sy, 220, 62, 12, PANEL_2, edge=LINE, line=1.2, alpha=dp)
        code(lbl, 34, sy + 20, 12, MUTED, weight=700, alpha=dp)
        text(val, 34, sy + 44, 24, col, 900, mono=True, alpha=dp)
    center("FTS5 BM25 + Graph", 128, 326, 15, MINT, 700, mono=True, alpha=dp)
    code("~/.local/state/super-desktop", 128, 354, 11, SUBTLE, align=0.5, alpha=dp)
    c.restore()

    # Bottom summary bar
    box(34, 542, w - 68, 52, 14, "#0F2B24", edge=MINT, line=1.8, alpha=out((t - 0.85) / 0.5))
    center(
        "Result: 1 changed file parsed · 411 cached · 0 bytes sent to cloud",
        w / 2.0,
        568,
        18,
        MINT,
        700,
        mono=True,
        alpha=out((t - 0.85) / 0.5),
        limit=w - 104,
    )


def scene_indexing(t):
    editorial(
        "HOW INDEXING WORKS",
        ["Zero setup.", "Auto-indexes locally."],
        [
            "Only changed files re-sync (~4 ms)",
            "by checking (mtime_ns, size).",
            "Dotfiles, keys & symlinks skipped.",
        ],
        t,
        936 if square else 690,
    )
    stage(draw_indexing_stage, 920, 620, t)


# ---------------------------------------------------------------------------
# Scene 2 (9.4 - 14.6s): What the Agent Gets Back (Graph + Exact Slice)
# ---------------------------------------------------------------------------
def draw_graph_stage(t):
    w, h = 920, 620
    panel(w, h, 30)
    code("WHAT THE AGENT GETS  ·  5 READ-ONLY MCP TOOLS", 34, 40, 18, MINT, weight=700)
    pill(w - 204, 22, 170, 34, "1-6 BFS HOPS", MINT, 0.14, 14)
    box(24, 72, w - 48, 2, 1, LINE)

    nodes = [
        ("cli.rs", 140, 162, BLUE),
        ("queries.rs", 448, 150, MINT),
        ("mcp.rs", 756, 162, GOLD),
        ("Player.gd", 150, 298, MINT),
        ("Hero.tscn", 448, 292, PEACH),
        ("Combat.cs", 748, 298, BLUE),
        ("Enemy.prefab", 448, 402, PEACH),
    ]
    edges = [
        (0, 1, 0.25),
        (2, 1, 0.35),
        (3, 4, 0.55),
        (1, 4, 0.70),
        (4, 6, 0.90),
        (5, 6, 1.00),
        (2, 5, 1.15),
    ]

    for a, b, delay in edges:
        x1, y1 = nodes[a][1], nodes[a][2]
        x2, y2 = nodes[b][1], nodes[b][2]
        p = ease((t - delay) / 0.55)
        if p > 0:
            c.move_to(x1, y1)
            c.line_to(mix(x1, x2, p), mix(y1, y2, p))
            stroke(MINT if b in (1, 4, 6) else BLUE, 2.8, 0.55)
            pulse = ((t - delay) * 0.85) % 1.0
            if t > delay + 0.3:
                dot(mix(x1, x2, pulse), mix(y1, y2, pulse), 5.5, MINT, 0.95)

    for idx, (label, nx, ny, col) in enumerate(nodes):
        np = spring((t - 0.12 - idx * 0.08) / 0.5)
        if np <= 0.02:
            continue
        zoom(nx, ny, np)
        glow(0, 0, 74, col, 0.18)
        box(-90, -26, 180, 52, 14, PANEL_2, edge=col, line=2.5)
        dot(-64, 0, 6, col)
        text(label, -48, 0, 18, WHITE, 700, mono=True, limit=124)
        c.restore()

    tools = ["code_explore", "code_slice", "code_impact", "code_trace", "code_status"]
    tw = 160
    start_x = (w - (tw * 5 + 12 * 4)) / 2.0
    active_idx = int((t * 1.1) % 5)
    for i, tool in enumerate(tools):
        tp = out((t - 0.55 - i * 0.08) / 0.42)
        tx = start_x + i * (tw + 12)
        is_on = i == active_idx
        pill(
            tx,
            456 + (1.0 - tp) * 16,
            tw,
            36,
            tool,
            MINT if is_on else MUTED,
            0.22 if is_on else 0.07,
            15,
            edge_alpha=0.95 if is_on else 0.38,
            alpha=tp,
        )

    # 2-line slice + callers output box
    box(34, 512, w - 68, 84, 14, BASE, edge=LINE, line=1.5)
    code("131 | pub fn query_explore(q: &str, budget: usize) -> Result<...>", 52, 540, 16, MINT, alpha=out((t - 0.85) / 0.45), limit=w - 110)
    code("  → Hop 1 callers: src/code_graph/cli.rs:590, src/mcp.rs:472", 52, 572, 15, MUTED, alpha=out((t - 1.0) / 0.45), limit=w - 110)


def scene_graph(t):
    editorial(
        "WHAT THE AGENT SEES",
        ["Exact lines.", "Real call graphs."],
        [
            "One tool call returns the exact symbol,",
            "multi-hop callers, and Godot / Unity",
            "scene & prefab links.",
        ],
        t,
        936 if square else 690,
    )
    stage(draw_graph_stage, 920, 620, t)


# ---------------------------------------------------------------------------
# Scene 3 (14.6 - 19.8s): How It Saves Tokens + Real Observed Savings
# ---------------------------------------------------------------------------
def draw_stats_stage(t):
    w, h = 920, 620
    panel(w, h, 30)
    code("HOW IT SAVES  ·  OBSERVED LIVE SESSIONS", 36, 40, 18, MINT, weight=700)
    pill(w - 196, 22, 160, 34, "● TELEMETRY", MINT, 0.14, 14)
    box(24, 72, w - 48, 2, 1, LINE)

    p_kpi = out((t - 0.10) / 0.5)
    avoided_val = 1591715 * ease((t - 0.18) / 1.35)
    returned_val = 194386 * ease((t - 0.25) / 1.25)
    saved_val = 1397329 * ease((t - 0.30) / 1.45)

    # Equation strip: Avoided - Returned = Saved
    kw = 258
    kpis = [
        ("FULL FILES AVOIDED", f"~{avoided_val / 1e6:.2f}M", RED, 36),
        ("SLICES RETURNED", f"~{returned_val / 1e3:.1f}k", BLUE, 331),
        ("NET SAVED (87%)", f"~{saved_val / 1e6:.1f}M" if saved_val >= 1e6 else fmt_int(saved_val), MINT, 626),
    ]
    for lbl, val, col, kx in kpis:
        box(kx, 96, kw, 114, 18, BASE, edge=col if col == MINT else LINE, line=2.0 if col == MINT else 1.5, alpha=p_kpi)
        code(lbl, kx + 20, 126, 14, MUTED, weight=700, alpha=p_kpi)
        text(val, kx + 20, 170, 40, col, 900, mono=True, alpha=p_kpi, limit=kw - 36)
    center("−", 312, 152, 34, MUTED, 900, alpha=p_kpi)
    center("=", 607, 152, 34, MINT, 900, alpha=p_kpi)

    rows = [
        ("SichWorld", "Godot + Rust + Web", 20, "~624.2k", 0.94),
        ("super-desktop", "Rust + Kotlin + Swift + C++", 17, "~547.8k", 0.90),
        ("DefendUSVR", "Unity C# + Prefabs + HLSL", 44, "~221.3k", 0.70),
        ("eastern_wars", "Godot game repo", 1, "~4.0k", 0.79),
    ]
    for i, (repo, stack, q, saved, pct) in enumerate(rows):
        ry = 246 + i * 86
        rp = out((t - 0.30 - i * 0.14) / 0.48)
        bp = ease((t - 0.45 - i * 0.16) / 0.95)
        box(36, ry, w - 72, 72, 14, PANEL_2, edge=LINE, line=1.2, alpha=rp)
        text(repo, 58, ry + 26, 23, WHITE, 800, alpha=rp)
        text(stack, 58, ry + 51, 15, SUBTLE, 500, alpha=rp)
        code(f"{q} q", 435, ry + 36, 18, MUTED, align=1.0, alpha=rp)
        bar_x, bar_w = 465, 225
        box(bar_x, ry + 30, bar_w, 12, 6, BASE, alpha=rp)
        if bp > 0:
            box(bar_x, ry + 30, bar_w * pct * bp, 12, 6, MINT, 0.95)
        code(saved, 780, ry + 36, 20, MINT, align=1.0, weight=700, alpha=rp)
        pill(798, ry + 20, 74, 32, f"{int(pct * 100)}%", MINT, 0.14, 15, alpha=rp)


def scene_savings(t):
    editorial(
        "HOW IT SAVES TOKENS",
        ["~1.4M tokens saved", "in real work."],
        [
            "Avoids reading whole files on every turn.",
            "Logged locally per query — up to 94%",
            "reduction across 4 real repos.",
        ],
        t,
        936 if square else 690,
    )
    stage(draw_stats_stage, 920, 620, t)


# ---------------------------------------------------------------------------
# Scene 4 (19.8 - 24.4s): One-Click Control + Privacy
# ---------------------------------------------------------------------------
def draw_controls_stage(t):
    w, h = 940, 620

    click_t = 1.15
    active_t = 2.05
    if t < click_t:
        cg_col, cg_txt, cg_state = RED, "◈ ● Off", "Disabled for session"
    elif t < active_t:
        cg_col, cg_txt, cg_state = GOLD, "◈ ● Ready", "Opted in · waiting for query"
    else:
        cg_col, cg_txt, cg_state = MINT, "◈ ● ~547.8k", "Active · 17 queries saved"

    # Desktop card (left)
    c.save()
    c.translate(20, 56)
    panel(590, 412, 28)
    box(22, 24, 6, 44, 3, MINT)
    logo(0, 64, 46, 40)
    text("Claude Code", 96, 40, 26, WHITE, 800)
    code("~/GitHub/super-desktop", 96, 65, 16, MUTED)

    sp = 1.0 + 0.08 * math.exp(-(((t - click_t) / 0.14) ** 2)) + 0.08 * math.exp(-(((t - active_t) / 0.14) ** 2))
    zoom(480, 46, sp)
    pill(-88, -22, 176, 44, cg_txt, cg_col, 0.18, 17, edge_alpha=0.95)
    c.restore()

    box(22, 92, 546, 2, 1, LINE)
    box(22, 114, 546, 218, 16, BASE, edge=LINE, line=1.2)
    code("> Refactor bridge handler routes", 42, 152, 18, WHITE)
    code('◈ code_explore("handle_client")', 42, 198, 18, MINT if t >= active_t else MUTED)
    code("  → 55 lines sliced  (90% saved)", 42, 234, 17, MINT if t >= active_t else SUBTLE)
    code(f"Status: {cg_state}", 42, 294, 17, cg_col, weight=700)
    code("Toggle synced over Protocol v3 (HTTPS/WSS)", 24, 372, 16, SUBTLE)
    c.restore()

    # 3 compact privacy chips under desktop card
    for i, lbl in enumerate(["Read-Only MCP", "Secrets Redacted", "0700 / 0600 Local"]):
        px = 20 + i * 200
        pill(px, 496, 188, 40, lbl, MINT, 0.11, 14, edge_alpha=0.58, alpha=out((t - 0.55 - i * 0.1) / 0.45))

    # Sync pulse curve desktop -> phone
    if t > click_t + 0.1:
        sp_p = ((t - click_t) * 1.1) % 1.0
        c.move_to(590, 102)
        c.curve_to(632, 102, 622, 232, 660, 232)
        stroke(cg_col, 3.0, 0.55)
        dot(mix(590, 660, sp_p), mix(102, 232, ease(sp_p)), 5.5, cg_col, 0.95)

    # Mobile phone frame (right)
    px, py, pw, ph = 656, 30, 266, 544
    c.save()
    c.translate(px, py)
    box(8, 20, pw, ph, 44, "#02070E", 0.55)
    box(0, 0, pw, ph, 42, "#0E1620", edge="#4D6270", line=3.0)
    box(pw / 2.0 - 44, 14, 88, 10, 5, "#060A0F")
    code("SUPER DESKTOP", 24, 48, 13, MINT, weight=700)
    text("Sessions", 24, 76, 28, WHITE, 900)

    tiles = [
        ("CODEX", "75% left", MUTED),
        ("TOKENS", "8.2K", MUTED),
        ("CODE GRAPH", "~1.4M" if t >= active_t else ("0" if t >= click_t else "Off"), cg_col),
        ("ACTIVE", "4", WHITE),
    ]
    tw = (pw - 44 - 8) / 2.0
    for i, (lbl, val, col) in enumerate(tiles):
        tx = 22 + (i % 2) * (tw + 8)
        ty = 112 + (i // 2) * 84
        hl = i == 2
        box(tx, ty, tw, 76, 12, PANEL_2 if hl else BASE, edge=cg_col if hl else LINE, line=2.0 if hl else 1.2)
        code(lbl, tx + 10, ty + 20, 11, cg_col if hl else SUBTLE, weight=700)
        text(val, tx + 10, ty + 50, 21, col, 900, mono=True, limit=tw - 18)

    box(22, 298, pw - 44, 178, 16, PANEL, edge=LINE, line=1.5)
    logo(0, 44, 326, 24)
    text("Claude Code", 64, 326, 16, WHITE, 800)
    code("super-desktop", 34, 358, 13, MUTED)
    pill(34, 384, pw - 68, 36, cg_txt, cg_col, 0.16, 14, edge_alpha=0.9)
    code("87% reduction · 82 q", 34, 444, 12, SUBTLE)
    code("Android  ·  iOS", pw / 2.0, 506, 13, MUTED, align=0.5)
    c.restore()

    if t < 2.2:
        p_move = ease(t / 0.9)
        pointer(mix(320, 505, p_move), mix(270, 108, p_move), t, click_t)


def scene_controls(t):
    editorial(
        "ONE-CLICK CONTROL",
        ["Toggle per card.", "Private on disk."],
        [
            "Click ◈ ● on desktop or Android/iOS.",
            "Pin Total saved in the 4 usage slots.",
            "Read-only MCP · Secrets scrubbed.",
        ],
        t,
        936 if square else 680,
    )
    stage(draw_controls_stage, 940, 620, t)


# ---------------------------------------------------------------------------
# Scene 5 (24.4 - 28.0s): Closing Lockup
# ---------------------------------------------------------------------------
def scene_outro(t):
    ribbons(t, -60, 540, W + 120, 190, 0.72)

    p_mark = out(t / 0.55)
    mark(mid - 140, 210 + (1.0 - p_mark) * 20, 1.15)

    p_title = out((t - 0.10) / 0.58)
    center(
        "Code Graph MCP",
        mid,
        346 + (1.0 - p_title) * 32,
        92 if square else 124,
        WHITE,
        900,
        alpha=p_title,
        limit=W - 100,
    )
    center(
        "Auto-wires Claude Code, Codex, OpenCode & Antigravity",
        mid,
        452 if square else 468,
        27 if square else 33,
        MINT,
        600,
        alpha=out((t - 0.22) / 0.55),
        limit=W - 100,
    )

    spacing = 212 if square else 260
    start_x = mid - spacing * 1.5
    ly = 626 if square else 642
    for i in range(4):
        lp = spring((t - 0.30 - i * 0.08) / 0.55)
        if lp <= 0.02:
            continue
        lx = start_x + i * spacing
        zoom(lx, ly, lp)
        glow(0, 0, 96, LOGO_COLORS[i], 0.18)
        box(-62, -62, 124, 124, 32, PANEL, edge=LOGO_COLORS[i], line=2.5)
        logo(i, 0, 0, 68)
        center(LOGO_NAMES[i], 0, 92, 20, MUTED, 600)
        c.restore()

    cp = out((t - 0.52) / 0.5)
    cmd_w = 720 if square else 780
    box(mid - cmd_w / 2.0, 796 + (1.0 - cp) * 20, cmd_w, 66, 33, "#0E2420", edge=MINT, line=2.5, alpha=cp)
    center("super-desktop code-graph enable --wire", mid, 829 + (1.0 - cp) * 20, 25 if square else 27, MINT, 700, mono=True, alpha=cp, limit=cmd_w - 48)

    center(
        "superdesktop.dmytrogladkyi.com/codegraph",
        mid,
        930,
        28 if square else 32,
        WHITE,
        700,
        mono=True,
        alpha=out((t - 0.65) / 0.5),
        limit=W - 100,
    )


SCENES = [scene_what_it_does, scene_indexing, scene_graph, scene_savings, scene_controls, scene_outro]


def frame(t):
    global c
    surface = cairo.ImageSurface(cairo.FORMAT_RGB24, W, 1080)
    c = cairo.Context(surface)
    c.set_line_cap(cairo.LINE_CAP_ROUND)
    c.set_line_join(cairo.LINE_JOIN_ROUND)
    c.set_source_surface(background)
    c.paint()

    i = max(j for j, v in enumerate(ENDS[:-1]) if t >= v)
    SCENES[i](t - ENDS[i])

    if i < 5:
        mark(58, 62, 0.92)
        code("CODE GRAPH MCP", W - 54, 62, 22, MINT, align=1.0, weight=700)
        for j in range(5):
            tw = (W - 112) / 5.0
            x = 56 + j * tw
            box(x, 1030, tw - 10, 4, 2, LINE)
            p = clamp((t - ENDS[j]) / (ENDS[j + 1] - ENDS[j]))
            if p > 0:
                box(x, 1030, (tw - 10) * p, 4, 2, MINT)

    for cut in ENDS[1:-1]:
        d = t - cut
        dur = 0.60
        if abs(d) >= dur / 2.0:
            continue
        p = clamp(0.5 + d / dur)
        for n, col in enumerate([MINT, "#123D3A", "#0B1820"]):
            l = (p - 0.50) * 3.75 * W - (0.37 + n * 0.15) * W
            r = (p - 0.50) * 3.75 * W + (1.34 - n * 0.15) * W
            path([(l + 145, 0), (r + 145, 0), (r - 145, 1080), (l - 145, 1080)], col)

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
    mid = W / 2.0
    background = make_bg()

    if args.still is not None:
        args.output.parent.mkdir(exist_ok=True, parents=True)
        frame(args.still).write_to_png(str(args.output))
    elif args.proof:
        args.output.mkdir(exist_ok=True, parents=True)
        samples = [2.4, 7.0, 12.2, 17.2, 22.4, 26.8]
        for j, t in enumerate(samples):
            frame(t).write_to_png(str(args.output / f"{args.format}-{j}-{t:.1f}s.png"))
    else:
        args.output.parent.mkdir(exist_ok=True, parents=True)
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
            "-profile:v",
            "high",
            "-level",
            "4.1",
            "-preset",
            "fast",
            "-threads",
            "8",
            "-crf",
            "18",
            "-movflags",
            "+faststart",
            "-metadata",
            "title=Code Graph MCP | SUPER DESKTOP",
            str(args.output),
        ]
        with subprocess.Popen(cmd, stdin=subprocess.PIPE) as proc:
            for f in range(FPS * DURATION):
                picture = frame(f / FPS)
                proc.stdin.write(picture.get_data())
            proc.stdin.close()
            if proc.wait():
                raise SystemExit("ffmpeg failed")
