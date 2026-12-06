import math
import os
import struct
import zlib

W, H = 128, 128


def clamp(v):
    return max(0, min(255, int(round(v))))


def blend(bg, fg, alpha):
    return (
        clamp(bg[0] * (1.0 - alpha) + fg[0] * alpha),
        clamp(bg[1] * (1.0 - alpha) + fg[1] * alpha),
        clamp(bg[2] * (1.0 - alpha) + fg[2] * alpha),
    )


def dist_seg(px, py, x1, y1, x2, y2):
    dx, dy = x2 - x1, y2 - y1
    l2 = dx * dx + dy * dy
    if l2 == 0:
        return math.hypot(px - x1, py - y1)
    t = max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / l2))
    return math.hypot(px - (x1 + t * dx), py - (y1 + t * dy))


def aa_stroke(d, radius):
    if d <= radius - 0.75:
        return 1.0
    if d >= radius + 0.75:
        return 0.0
    return (radius + 0.75 - d) / 1.5


segs_m = [
    (28, 86, 38, 36),
    (38, 36, 56, 68),
    (56, 68, 72, 36),
    (72, 36, 64, 86),
]
segs_w = [
    (60, 44, 70, 92),
    (70, 92, 84, 60),
    (84, 60, 96, 92),
    (96, 92, 104, 44),
]

rows = []
for y in range(H):
    row = bytearray([0])
    for x in range(W):
        bg = (27, 27, 30)
        glow = max(0.0, 1.0 - math.hypot(x - 64, y - 54) / 76.0)
        c = (
            clamp(bg[0] + glow * 26),
            clamp(bg[1] + glow * 28),
            clamp(bg[2] + glow * 38),
        )
        dm = min(dist_seg(x, y, *s) for s in segs_m)
        am = aa_stroke(dm, 5.2)
        if am > 0:
            c = blend(c, (245, 245, 247), am)
        dw = min(dist_seg(x, y, *s) for s in segs_w)
        aw = aa_stroke(dw, 4.8)
        if aw > 0:
            c = blend(c, (134, 214, 161), aw)
        row.extend(c)
    rows.append(bytes(row))

raw = b"".join(rows)


def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)


ihdr = struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")

os.makedirs("aidoku/sources/zh.miwumh/res", exist_ok=True)
with open("aidoku/sources/zh.miwumh/res/icon.png", "wb") as f:
    f.write(png)
