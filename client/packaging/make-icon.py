#!/usr/bin/env python3
"""Draws the app icon (same design as assets/sidequest-mail.svg) with Pillow, supersampled.
Writes assets/sidequest-mail-256.png, -48.png and icon-128.rgba (the window icon, raw RGBA)."""
from PIL import Image, ImageDraw
import os
S = 1024
k = S / 256
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
# gradient background clipped to a rounded square
bg = Image.new("RGBA", (S, S))
px = bg.load()
a, b = (0x2d, 0x17, 0x58), (0x12, 0x0a, 0x24)
for y in range(S):
    for x in range(S):
        t = (x + y) / (2 * S)
        px[x, y] = tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3)) + (255,)
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([0, 0, S - 1, S - 1], radius=56 * k, fill=255)
img.paste(bg, (0, 0), mask)
d = ImageDraw.Draw(img)
d.rounded_rectangle([44 * k, 88 * k, 212 * k, 198 * k], radius=16 * k, fill=(0xf3, 0xe9, 0xff, 255))
pts = [(48 * k, 98 * k), (128 * k, 160 * k), (208 * k, 98 * k)]
d.line(pts, fill=(0xff, 0x3f, 0xa4, 255), width=int(11 * k), joint="curve")
for p in (pts[0], pts[2]):
    r = 5.5 * k
    d.ellipse([p[0] - r, p[1] - r, p[0] + r, p[1] + r], fill=(0xff, 0x3f, 0xa4, 255))
cx, cy, r = 198 * k, 76 * k, 32 * k
d.ellipse([cx - r - 6 * k, cy - r - 6 * k, cx + r + 6 * k, cy + r + 6 * k], fill=(0x12, 0x0a, 0x24, 255))
d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(0xff, 0xd2, 0x3f, 255))
d.rounded_rectangle([192.5 * k, 57 * k, 203.5 * k, 81 * k], radius=5.5 * k, fill=(0x3a, 0x22, 0x60, 255))
d.ellipse([(198 - 6.5) * k, (92 - 6.5) * k, (198 + 6.5) * k, (92 + 6.5) * k], fill=(0x3a, 0x22, 0x60, 255))
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "assets")
img.resize((256, 256), Image.LANCZOS).save(os.path.join(out, "sidequest-mail-256.png"))
img.resize((48, 48), Image.LANCZOS).save(os.path.join(out, "sidequest-mail-48.png"))
open(os.path.join(out, "icon-128.rgba"), "wb").write(img.resize((128, 128), Image.LANCZOS).tobytes())
