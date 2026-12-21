#!/usr/bin/env python3
"""Draws the folder icons Yile comes with into Icons/Yile/ (256 px PNGs): Yile's own folder with a symbol on it,
plus one copy per folder colour (Art.red.png ...), which Yile uses when a folder with that icon gets that colour.
Run from the repo root: python assets/make-folder-icons.py  (needs pycairo)."""
import math, os, cairo

S = 256
BASE = (240, 184, 64)
# Yile's folder colours (src/foldericons.rs COLORS, plus "white" from the color rules).
COLORS = {"red": (248, 113, 113), "orange": (251, 146, 60), "yellow": (250, 204, 21), "green": (74, 222, 128),
          "teal": (45, 212, 191), "blue": (96, 165, 250), "purple": (192, 132, 252), "pink": (244, 114, 182),
          "white": (240, 240, 240)}
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "Icons", "Yile")

def rgb(c, f=1.0):
    return tuple(min(255, v * f) / 255 for v in c)

def rrect(cr, x, y, w, h, nw, ne, se, sw):
    cr.new_sub_path()
    cr.arc(x + w - ne, y + ne, ne, -math.pi / 2, 0) if ne else cr.move_to(x + w, y)
    cr.arc(x + w - se, y + h - se, se, 0, math.pi / 2) if se else cr.line_to(x + w, y + h)
    cr.arc(x + sw, y + h - sw, sw, math.pi / 2, math.pi) if sw else cr.line_to(x, y + h)
    cr.arc(x + nw, y + nw, nw, math.pi, 1.5 * math.pi) if nw else cr.line_to(x, y)
    cr.close_path()

def folder(cr):
    # Same shape as Yile's built-in folder (src/ui/fileicon.rs).
    # Edges on whole pixels, so they're crisp.
    x0, y0, x1, y1 = (round(v) for v in (S * 0.04, S * 0.1, S * 0.96, S * 0.9))
    w, h = x1 - x0, y1 - y0
    r = S * 0.09
    back_top = round(y0 + h * 0.14)
    cr.set_source_rgb(*rgb(BASE, 0.72))
    # Tab and back as one shape, so no seam shows where they meet.
    rrect(cr, x0, y0, w * 0.42, back_top - y0 + r, r, r, 0, 0)
    rrect(cr, x0, back_top, w, y1 - back_top, 0, r, r, r)
    cr.set_fill_rule(cairo.FILL_RULE_WINDING); cr.fill()
    ft = round(y0 + h * 0.3)
    cr.set_source_rgb(*rgb(BASE))
    rrect(cr, x0, ft, w, y1 - ft, r, r, r, r); cr.fill()
    return (x0, ft, x1, y1)

class Pen:
    """Draws in a square box (0..1 units) on the folder's front."""
    def __init__(self, cr, front):
        x0, y0, x1, y1 = front
        s = (y1 - y0) * 0.68
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2 + (y1 - y0) * 0.03
        self.cr, self.bx, self.by, self.s = cr, cx - s / 2, cy - s / 2, s
        self.col = rgb(BASE, 0.48)
        cr.set_line_cap(cairo.LINE_CAP_ROUND); cr.set_line_join(cairo.LINE_JOIN_ROUND)
        cr.set_line_width(s * 0.11)
    def p(self, x, y): return self.bx + x * self.s, self.by + y * self.s
    def poly(self, pts, fill=True, close=True):
        cr = self.cr; cr.move_to(*self.p(*pts[0]))
        for q in pts[1:]: cr.line_to(*self.p(*q))
        if close: cr.close_path()
        self._done(fill)
    def line(self, *pts): self.poly(pts, fill=False, close=False)
    def circle(self, x, y, r, fill=True):
        self.cr.new_sub_path(); self.cr.arc(*self.p(x, y), r * self.s, 0, 2 * math.pi); self._done(fill)
    def arc(self, x, y, r, a0, a1):
        self.cr.new_sub_path(); self.cr.arc(*self.p(x, y), r * self.s, math.radians(a0), math.radians(a1)); self._done(False)
    def rect(self, x, y, w, h, rad=0.06, fill=True):
        X, Y = self.p(x, y); r = rad * self.s
        rrect(self.cr, X, Y, w * self.s, h * self.s, r, r, r, r); self._done(fill)
    def width(self, f): self.cr.set_line_width(self.s * f)
    def erase(self):  # draw in the folder colour (holes)
        self.col = rgb(BASE)
    def ink(self): self.col = rgb(BASE, 0.48)
    def _done(self, fill):
        self.cr.set_source_rgb(*self.col)
        self.cr.fill() if fill else self.cr.stroke()

def star(c, cx=0.5, cy=0.53, R=0.52, r=0.22):
    pts = []
    for i in range(10):
        a = -math.pi / 2 + i * math.pi / 5
        rr = R if i % 2 == 0 else r
        pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
    c.cr.move_to(*c.p(*pts[0]))
    for q in pts[1:]: c.cr.line_to(*c.p(*q))
    c.cr.close_path(); c._done(True)

def heart(c):
    cr = c.cr
    cr.move_to(*c.p(0.5, 0.95))
    cr.curve_to(*c.p(0.05, 0.6), *c.p(-0.05, 0.12), *c.p(0.27, 0.08))
    cr.curve_to(*c.p(0.4, 0.06), *c.p(0.48, 0.15), *c.p(0.5, 0.24))
    cr.curve_to(*c.p(0.52, 0.15), *c.p(0.6, 0.06), *c.p(0.73, 0.08))
    cr.curve_to(*c.p(1.05, 0.12), *c.p(0.95, 0.6), *c.p(0.5, 0.95))
    cr.close_path(); c._done(True)

def art(c):  # brush
    c.width(0.2); c.line((0.82, 0.08), (0.42, 0.55))
    c.cr.move_to(*c.p(0.36, 0.5)); c.cr.curve_to(*c.p(0.12, 0.5), *c.p(0.2, 0.86), *c.p(0.02, 0.95))
    c.cr.curve_to(*c.p(0.35, 0.98), *c.p(0.55, 0.82), *c.p(0.48, 0.62)); c.cr.close_path(); c._done(True)

def crossed(c):
    c.width(0.17); c.line((0.12, 0.08), (0.88, 0.92)); c.line((0.88, 0.08), (0.12, 0.92))

def favorites(c): star(c)

def games(c):  # gamepad
    cr = c.cr
    cr.move_to(*c.p(0.22, 0.22)); cr.line_to(*c.p(0.78, 0.22))
    cr.curve_to(*c.p(1.0, 0.22), *c.p(1.06, 0.82), *c.p(0.88, 0.86))
    cr.curve_to(*c.p(0.76, 0.88), *c.p(0.7, 0.66), *c.p(0.6, 0.66))
    cr.line_to(*c.p(0.4, 0.66))
    cr.curve_to(*c.p(0.3, 0.66), *c.p(0.24, 0.88), *c.p(0.12, 0.86))
    cr.curve_to(*c.p(-0.06, 0.82), *c.p(0.0, 0.22), *c.p(0.22, 0.22)); cr.close_path(); c._done(True)
    c.erase(); c.width(0.08)
    c.line((0.17, 0.43), (0.35, 0.43)); c.line((0.26, 0.34), (0.26, 0.52))
    c.circle(0.68, 0.38, 0.05); c.circle(0.79, 0.5, 0.05); c.ink()

def media(c):  # film frame with play
    c.rect(0.0, 0.1, 1.0, 0.8, 0.1)
    c.erase(); c.poly([(0.38, 0.3), (0.72, 0.5), (0.38, 0.7)])
    for y in (0.18, 0.74):
        for x in (0.08, 0.3, 0.52, 0.74):
            c.rect(x, y, 0.13, 0.08, 0.02)
    c.ink()

def torrents(c):  # magnet
    c.width(0.24); c.cr.set_line_cap(cairo.LINE_CAP_BUTT)
    c.cr.new_sub_path(); c.cr.move_to(*c.p(0.2, 0.05)); c.cr.line_to(*c.p(0.2, 0.5))
    c.cr.arc_negative(*c.p(0.5, 0.5), 0.3 * c.s, math.pi, 0); c.cr.line_to(*c.p(0.8, 0.05)); c._done(False)
    c.erase(); c.width(0.26); c.line((0.2, 0.2), (0.2, 0.22)); c.line((0.8, 0.2), (0.8, 0.22)); c.ink()
    c.cr.set_line_cap(cairo.LINE_CAP_ROUND)

def git(c):  # branch graph
    c.width(0.11)
    c.line((0.28, 0.18), (0.28, 0.82))
    c.cr.move_to(*c.p(0.74, 0.3)); c.cr.curve_to(*c.p(0.74, 0.62), *c.p(0.28, 0.5), *c.p(0.28, 0.75)); c._done(False)
    for x, y in ((0.28, 0.15), (0.28, 0.85), (0.74, 0.25)):
        c.circle(x, y, 0.13)

def dev(c):  # </>
    c.width(0.13)
    c.line((0.3, 0.2), (0.04, 0.5), (0.3, 0.8)); c.line((0.7, 0.2), (0.96, 0.5), (0.7, 0.8)); c.line((0.58, 0.1), (0.42, 0.9))

def archive(c):  # box
    c.rect(0.0, 0.12, 1.0, 0.24, 0.05); c.rect(0.07, 0.4, 0.86, 0.5, 0.06)
    c.erase(); c.width(0.1); c.line((0.36, 0.55), (0.64, 0.55)); c.ink()

def backup(c):  # circular arrows
    c.width(0.13); c.arc(0.5, 0.5, 0.38, 200, 340); c.arc(0.5, 0.5, 0.38, 20, 160)
    c.poly([(0.88, 0.25), (0.96, 0.52), (0.7, 0.45)]); c.poly([(0.12, 0.75), (0.04, 0.48), (0.3, 0.55)])

def books(c):
    c.rect(0.02, 0.12, 0.22, 0.82, 0.04); c.rect(0.3, 0.05, 0.2, 0.89, 0.04)
    c.cr.save(); c.cr.translate(*c.p(0.72, 0.94)); c.cr.rotate(math.radians(-16)); c.cr.translate(-c.p(0.72, 0.94)[0], -c.p(0.72, 0.94)[1])
    c.rect(0.6, 0.12, 0.22, 0.82, 0.04); c.cr.restore()

def camera(c):
    c.rect(0.0, 0.25, 1.0, 0.65, 0.1); c.rect(0.3, 0.12, 0.4, 0.2, 0.04)
    c.erase(); c.circle(0.5, 0.57, 0.22); c.ink(); c.circle(0.5, 0.57, 0.12)

def done(c):
    c.width(0.17); c.line((0.08, 0.52), (0.38, 0.82), (0.92, 0.2))

def important(c):
    c.width(0.2); c.line((0.5, 0.08), (0.5, 0.6)); c.circle(0.5, 0.86, 0.11)

def private(c):  # lock
    c.width(0.13); c.arc(0.5, 0.38, 0.25, 180, 360); c.line((0.25, 0.38), (0.25, 0.5)); c.line((0.75, 0.38), (0.75, 0.5))
    c.rect(0.1, 0.45, 0.8, 0.53, 0.08); c.erase(); c.circle(0.5, 0.67, 0.08); c.line((0.5, 0.7), (0.5, 0.82)); c.ink()

def love(c): heart(c)

def tools(c):  # wrench
    c.width(0.17); c.line((0.2, 0.84), (0.6, 0.42))
    c.circle(0.68, 0.32, 0.25); c.erase(); c.poly([(0.68, 0.32), (0.86, 0.0), (1.05, 0.18)]); c.circle(0.68, 0.32, 0.09); c.ink()

def models3d(c):  # cube
    top = [(0.5, 0.02), (0.95, 0.26), (0.5, 0.5), (0.05, 0.26)]
    c.poly(top); c.col = rgb(BASE, 0.62); c.poly([(0.05, 0.3), (0.47, 0.54), (0.47, 0.98), (0.05, 0.74)])
    c.col = rgb(BASE, 0.38); c.poly([(0.95, 0.3), (0.53, 0.54), (0.53, 0.98), (0.95, 0.74)]); c.ink()

def old(c):  # clock
    c.width(0.11); c.circle(0.5, 0.5, 0.44, fill=False); c.line((0.5, 0.22), (0.5, 0.5), (0.72, 0.62))

def work(c):  # briefcase
    c.width(0.1); c.rect(0.32, 0.08, 0.36, 0.2, 0.06, fill=False)
    c.rect(0.0, 0.25, 1.0, 0.68, 0.1); c.erase(); c.width(0.07); c.line((0.0, 0.52), (1.0, 0.52)); c.ink()

def ai(c):  # sparkles
    def spark(cx, cy, r):
        k = r * 0.22
        c.poly([(cx, cy - r), (cx + k, cy - k), (cx + r, cy), (cx + k, cy + k), (cx, cy + r), (cx - k, cy + k), (cx - r, cy), (cx - k, cy - k)])
    spark(0.4, 0.55, 0.42); spark(0.82, 0.2, 0.2)

def music(c):
    c.width(0.11); c.line((0.38, 0.8), (0.38, 0.12), (0.9, 0.02), (0.9, 0.7))
    c.circle(0.26, 0.82, 0.15); c.circle(0.78, 0.72, 0.15)

def photos(c):
    c.rect(0.0, 0.08, 1.0, 0.84, 0.08); c.erase()
    c.poly([(0.08, 0.84), (0.38, 0.4), (0.62, 0.84)]); c.poly([(0.48, 0.84), (0.7, 0.55), (0.92, 0.84)]); c.circle(0.75, 0.3, 0.09); c.ink()

def screenshots(c):  # corner brackets
    c.width(0.11)
    for (x, y, dx, dy) in ((0.06, 0.06, 1, 1), (0.94, 0.06, -1, 1), (0.06, 0.94, 1, -1), (0.94, 0.94, -1, -1)):
        c.line((x + dx * 0.28, y), (x, y), (x, y + dy * 0.28))
    c.circle(0.5, 0.5, 0.15)

def videos(c):
    c.rect(0.0, 0.2, 0.68, 0.6, 0.1); c.poly([(0.74, 0.5), (1.0, 0.26), (1.0, 0.74)])

def apps(c):  # 2x2 grid
    for x in (0.02, 0.55):
        for y in (0.02, 0.55):
            c.rect(x, y, 0.43, 0.43, 0.1)

def mods(c):  # puzzle piece
    c.rect(0.08, 0.25, 0.67, 0.67, 0.06); c.circle(0.42, 0.18, 0.13); c.circle(0.82, 0.58, 0.13)
    c.erase(); c.circle(0.08, 0.58, 0.12); c.ink()

def school(c):  # mortarboard
    c.poly([(0.5, 0.12), (1.0, 0.38), (0.5, 0.62), (0.0, 0.38)])
    c.cr.move_to(*c.p(0.2, 0.5)); c.cr.line_to(*c.p(0.2, 0.78)); c.cr.curve_to(*c.p(0.35, 0.92), *c.p(0.65, 0.92), *c.p(0.8, 0.78)); c.cr.line_to(*c.p(0.8, 0.5)); c.cr.line_to(*c.p(0.5, 0.66)); c.cr.close_path(); c._done(True)
    c.width(0.06); c.line((0.92, 0.42), (0.92, 0.78))

def trash(c):
    c.width(0.1); c.line((0.05, 0.18), (0.95, 0.18)); c.line((0.36, 0.18), (0.4, 0.05), (0.6, 0.05), (0.64, 0.18))
    c.poly([(0.13, 0.28), (0.87, 0.28), (0.8, 0.98), (0.2, 0.98)])

def downloads(c):
    c.width(0.14); c.line((0.5, 0.02), (0.5, 0.6)); c.poly([(0.18, 0.48), (0.82, 0.48), (0.5, 0.82)]); c.line((0.08, 0.96), (0.92, 0.96))

def documents(c):
    c.width(0.11)
    for y, x2 in ((0.12, 1.0), (0.37, 1.0), (0.62, 1.0), (0.87, 0.6)):
        c.line((0.0, y), (x2, y))

ICONS = {
    "Art": art, "Crossed out": crossed, "Favorites": favorites, "Games": games, "Media": media, "Torrents": torrents,
    "Git": git, "Dev": dev, "Archive": archive, "Backup": backup, "Books": books, "Camera": camera, "Done": done,
    "Important": important, "Private": private, "Love": love, "Tools": tools, "3D": models3d, "Old": old, "Work": work,
    "AI": ai, "Music": music, "Photos": photos, "Screenshots": screenshots, "Videos": videos, "Apps": apps, "Mods": mods,
    "School": school, "Trash": trash, "Downloads": downloads, "Documents": documents,
}


# ---- kinds of websites (no logos, just what the site is for) ----

def video_site(c):
    c.width(0.1); c.rect(0.0, 0.08, 1.0, 0.72, 0.08, fill=False); c.poly([(0.4, 0.28), (0.66, 0.44), (0.4, 0.6)])
    c.line((0.3, 0.95), (0.7, 0.95))

def streaming(c):
    c.circle(0.5, 0.5, 0.13); c.width(0.1)
    c.arc(0.5, 0.5, 0.3, 140, 220); c.arc(0.5, 0.5, 0.3, -40, 40); c.arc(0.5, 0.5, 0.48, 145, 215); c.arc(0.5, 0.5, 0.48, -35, 35)

def social(c):
    c.circle(0.32, 0.28, 0.16); c.circle(0.72, 0.34, 0.13)
    c.cr.new_sub_path(); c.cr.arc(*c.p(0.32, 0.95), 0.3 * c.s, math.pi, 2 * math.pi); c.cr.close_path(); c._done(True)
    c.cr.new_sub_path(); c.cr.arc(*c.p(0.75, 0.92), 0.24 * c.s, math.pi, 2 * math.pi); c.cr.close_path(); c._done(True)

def chat(c):
    c.rect(0.0, 0.05, 0.68, 0.48, 0.12); c.poly([(0.12, 0.5), (0.3, 0.5), (0.1, 0.68)])
    c.rect(0.34, 0.4, 0.66, 0.44, 0.12); c.poly([(0.88, 0.8), (0.7, 0.8), (0.9, 0.98)])
    c.erase(); c.width(0.06); c.line((0.48, 0.55), (0.86, 0.55)); c.line((0.48, 0.69), (0.76, 0.69)); c.ink()

def mentions(c):  # @
    c.width(0.1); c.circle(0.5, 0.5, 0.17, fill=False)
    cr = c.cr; cr.new_sub_path(); cr.move_to(*c.p(0.67, 0.32)); cr.line_to(*c.p(0.67, 0.6))
    cr.arc_negative(*c.p(0.8, 0.6), 0.13 * c.s, math.pi, 0); cr.line_to(*c.p(0.93, 0.5))
    cr.arc_negative(*c.p(0.5, 0.5), 0.43 * c.s, 0, math.radians(55)); c._done(False)

def gallery(c):  # easel
    c.width(0.09); c.line((0.5, 0.0), (0.5, 0.1)); c.line((0.3, 0.6), (0.12, 1.0)); c.line((0.7, 0.6), (0.88, 1.0)); c.line((0.5, 0.6), (0.5, 0.95))
    c.rect(0.08, 0.08, 0.84, 0.56, 0.05); c.erase(); c.poly([(0.18, 0.56), (0.38, 0.28), (0.56, 0.56)]); c.circle(0.72, 0.26, 0.07); c.ink()

def booru(c):  # tag
    c.poly([(0.04, 0.12), (0.5, 0.12), (0.98, 0.56), (0.56, 0.98), (0.04, 0.5)])
    c.erase(); c.circle(0.26, 0.33, 0.09); c.ink()

def furry_art(c):  # paw print
    c.cr.save(); c.cr.translate(*c.p(0.5, 0.7)); c.cr.scale(1.0, 0.82); c.cr.arc(0, 0, 0.27 * c.s, 0, 2 * math.pi); c.cr.restore(); c._done(True)
    for x, y, r in ((0.13, 0.42, 0.11), (0.35, 0.18, 0.12), (0.65, 0.18, 0.12), (0.87, 0.42, 0.11)):
        c.circle(x, y, r)

def pony_art(c):  # horseshoe, open side down
    c.width(0.22); c.cr.set_line_cap(cairo.LINE_CAP_BUTT)
    c.cr.new_sub_path(); c.cr.move_to(*c.p(0.2, 0.95)); c.cr.line_to(*c.p(0.2, 0.48))
    c.cr.arc(*c.p(0.5, 0.48), 0.3 * c.s, math.pi, 2 * math.pi); c.cr.line_to(*c.p(0.8, 0.95)); c._done(False)
    c.cr.set_line_cap(cairo.LINE_CAP_ROUND)
    c.rect(0.04, 0.88, 0.32, 0.1, 0.03); c.rect(0.64, 0.88, 0.32, 0.1, 0.03)
    c.erase()
    for x, y in ((0.2, 0.55), (0.2, 0.75), (0.8, 0.55), (0.8, 0.75), (0.32, 0.26), (0.68, 0.26)):
        c.circle(x, y, 0.035)
    c.ink()

def web(c):  # globe
    c.width(0.08); c.circle(0.5, 0.5, 0.46, fill=False)
    c.cr.save(); c.cr.translate(*c.p(0.5, 0.5)); c.cr.scale(0.42, 1.0); c.cr.arc(0, 0, 0.46 * c.s, 0, 2 * math.pi); c.cr.restore(); c._done(False)
    c.line((0.04, 0.5), (0.96, 0.5)); c.line((0.12, 0.28), (0.88, 0.28)); c.line((0.12, 0.72), (0.88, 0.72))

def shop(c):  # bag
    c.width(0.09); c.arc(0.5, 0.3, 0.2, 180, 360); c.line((0.3, 0.3), (0.3, 0.38)); c.line((0.7, 0.3), (0.7, 0.38))
    c.poly([(0.1, 0.3), (0.9, 0.3), (0.96, 0.98), (0.04, 0.98)])

def forum(c):  # threads
    for y in (0.12, 0.5, 0.88):
        c.circle(0.1, y, 0.1)
    c.width(0.1)
    for y, x2 in ((0.12, 0.96), (0.5, 0.82), (0.88, 0.9)):
        c.line((0.32, y), (x2, y))

def links(c):  # chain
    c.width(0.11)
    c.cr.save(); c.cr.translate(*c.p(0.5, 0.5)); c.cr.rotate(math.radians(-45)); c.cr.translate(-c.p(0.5, 0.5)[0], -c.p(0.5, 0.5)[1])
    c.rect(0.0, 0.33, 0.6, 0.34, 0.17, fill=False); c.rect(0.4, 0.33, 0.6, 0.34, 0.17, fill=False)
    c.cr.restore()

def cloud(c):
    for x, y, r in ((0.24, 0.62, 0.24), (0.5, 0.42, 0.32), (0.77, 0.6, 0.23)):
        c.circle(x, y, r)
    c.rect(0.0, 0.6, 1.0, 0.3, 0.15)

def anime_art(c):  # a big shiny eye under a thick lash line
    cr = c.cr
    # Iris: tall oval, its top tucked under the lash.
    cr.save(); cr.translate(*c.p(0.52, 0.62)); cr.scale(0.72, 1.0); cr.arc(0, 0, 0.38 * c.s, 0, 2 * math.pi); cr.restore(); c._done(True)
    c.erase(); cr.save(); cr.translate(*c.p(0.52, 0.66)); cr.scale(0.72, 1.0); cr.arc(0, 0, 0.18 * c.s, 0, 2 * math.pi); cr.restore()
    c.cr.set_source_rgb(*rgb(BASE, 0.7)); cr.fill(); c.ink()
    c.erase(); c.circle(0.4, 0.5, 0.11); c.circle(0.64, 0.8, 0.05); c.ink()
    # Lash line with a flick at the outer corner.
    cr.move_to(*c.p(-0.04, 0.42)); cr.curve_to(*c.p(0.2, 0.1), *c.p(0.75, 0.06), *c.p(1.0, 0.3))
    cr.line_to(*c.p(1.06, 0.16)); cr.line_to(*c.p(1.04, 0.4))
    cr.curve_to(*c.p(0.78, 0.2), *c.p(0.25, 0.22), *c.p(0.04, 0.48)); cr.close_path(); c._done(True)

def western_art(c):  # a comic-book burst
    pts = []
    n = 12
    for i in range(n * 2):
        a = -math.pi / 2 + i * math.pi / n
        rr = (0.6 if i % 4 == 0 else 0.52) if i % 2 == 0 else 0.33
        pts.append((0.5 + rr * math.cos(a), 0.5 + rr * math.sin(a)))
    c.poly(pts)
    c.erase(); c.width(0.09); c.line((0.5, 0.3), (0.5, 0.54)); c.circle(0.5, 0.69, 0.055); c.ink()

WEB = {
    "Video site": video_site, "Streaming": streaming, "Social": social, "Chat": chat, "Mentions": mentions,
    "Gallery": gallery, "Booru": booru, "Anime art": anime_art, "Western art": western_art, "Furry art": furry_art,
    "Pony art": pony_art, "Web": web, "Shop": shop,
    "Forum": forum, "Links": links, "Cloud": cloud,
}

def draw_all(folder_name, icons):
    global BASE
    out = os.path.join(OUT, folder_name) if folder_name else OUT
    os.makedirs(out, exist_ok=True)
    for name, draw in icons.items():
        for suffix, col in [("", (240, 184, 64))] + [("." + k, v) for k, v in COLORS.items()]:
            BASE = col
            surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, S, S)
            cr = cairo.Context(surf)
            draw(Pen(cr, folder(cr)))
            surf.write_to_png(os.path.join(out, f"{name}{suffix}.png"))
    return len(icons)

n = draw_all("", ICONS) + draw_all("Web", WEB)
print(f"{n} icons (and {len(COLORS)} colours of each) in {os.path.normpath(OUT)}")
