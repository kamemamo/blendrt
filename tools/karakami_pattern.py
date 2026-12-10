#!/usr/bin/env python3
"""唐紙（段階 38）の文様の表を作る: src/data/kiri.png

使い方: Blender の Python（numpy が要る）で  python3 tools/karakami_pattern.py [確かめ用の白黒の絵.png]
できた表はリポジトリに入れてあるので、ふだんは動かさなくてよい。

五七の桐: 下に 3 枚の葉、上に 3 本の花（真ん中 7 輪、左右 5 輪ずつ）。形は、実物の版木を写したものではなく、ここにある点と円から
作った簡略なもの。kiri.png は 512 × 512 の灰色で、−1〜1 の正方形（上が +y）の中の、縁までの符号つきの距離（中が正）。
値 v（0〜255）は 距離 = (v − 127.5) / 127.5 × RANGE（紋の幅の半分を 1 として）
"""
import os
import struct
import sys
import zlib

import numpy as np

N, SS = 512, 4            # 表の 1 辺、形を塗るときの細かさ
RANGE = 0.06              # 表に入れる距離の範囲
M = N * SS
ax = (np.arange(M) + 0.5) / M * 2 - 1
X, Y = np.meshgrid(ax, -ax)


def smooth(points, n=12):
    """角（3 つめの値が 1 の点）を残して、点の間を Catmull-Rom でつなぐ"""
    out, k = [], len(points)
    P = np.array([p[:2] for p in points], float)
    corner = [len(p) > 2 and p[2] for p in points]
    for i in range(k - 1):
        p0 = P[i] if i == 0 or corner[i] else P[i - 1]
        p3 = P[i + 1] if i + 2 >= k or corner[i + 1] else P[i + 2]
        p1, p2 = P[i], P[i + 1]
        for t in np.arange(n) / n:
            out.append(0.5 * (2 * p1 + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t * t + (3 * p1 - p0 - 3 * p2 + p3) * t ** 3))
    out.append(P[-1])
    return np.array(out)


def fill(poly):
    """多角形の中（偶奇の規則）"""
    inside = np.zeros((M, M), bool)
    for (x0, y0), (x1, y1) in zip(poly, np.roll(poly, -1, 0)):
        if y0 == y1:
            continue
        rows = (-ax > min(y0, y1)) & (-ax <= max(y0, y1))
        xc = x0 + (-ax[rows] - y0) * (x1 - x0) / (y1 - y0)
        inside[rows] ^= ax[None, :] < xc[:, None]
    return inside


def stroke(pts, w0, w1=None):
    """折れ線を、太さ（半分）w0 → w1 で塗る"""
    w1 = w0 if w1 is None else w1
    pts = np.asarray(pts, float)
    out = np.zeros((M, M), bool)
    for i, (a, b) in enumerate(zip(pts[:-1], pts[1:])):
        d = b - a
        t = np.clip(((X - a[0]) * d[0] + (Y - a[1]) * d[1]) / max(d @ d, 1e-12), 0, 1)
        w = w0 + (w1 - w0) * (i + t) / (len(pts) - 1)
        out |= (X - a[0] - t * d[0]) ** 2 + (Y - a[1] - t * d[1]) ** 2 < w * w
    return out


def place(pts, at, deg, scale):
    c, s = np.cos(np.radians(deg)), np.sin(np.radians(deg))
    p = np.asarray(pts, float)[:, :2] * scale
    return np.column_stack([at[0] + c * p[:, 0] - s * p[:, 1], at[1] + s * p[:, 0] + c * p[:, 1]])


# 葉の右半分の輪郭（付け根が原点、先が −y）。5 つに切れ込んだ広い葉
HALF = [(0, 0.0, 1), (0.10, 0.13), (0.27, 0.15), (0.40, 0.05), (0.54, 0.04, 1), (0.50, -0.14), (0.40, -0.30, 1),
        (0.49, -0.38), (0.53, -0.53, 1), (0.36, -0.57), (0.20, -0.72), (0.0, -1.0, 1)]
half = smooth(HALF)
LEAF = np.vstack([half, (half * [-1, 1])[::-1][1:-1]])
# 葉脈: 主脈と、左右の切れ込みの先へ向かう脈と、そこからの枝
VEIN = [([(0, -0.02), (0, -0.90)], 0.013, 0.004)]
for sx in (-1, 1):
    VEIN += [([(0, -0.03), (sx * 0.22, -0.02), (sx * 0.46, 0.01)], 0.010, 0.004),
             ([(0, -0.06), (sx * 0.22, -0.24), (sx * 0.46, -0.48)], 0.011, 0.004),
             ([(0, -0.40), (sx * 0.12, -0.53), (sx * 0.22, -0.62)], 0.008, 0.003),
             ([(sx * 0.15, -0.18), (sx * 0.30, -0.18), (sx * 0.42, -0.20)], 0.007, 0.003),
             ([(sx * 0.13, -0.025), (sx * 0.22, 0.05), (sx * 0.28, 0.11)], 0.007, 0.003),
             ([(sx * 0.17, -0.20), (sx * 0.20, -0.36), (sx * 0.24, -0.50)], 0.007, 0.003)]


def leaf(at, deg, scale):
    m = fill(place(LEAF, at, deg, scale))
    for pts, w0, w1 in VEIN:
        m &= ~stroke(place(pts, at, deg, scale), w0 * scale ** 0.5, w1 * scale ** 0.5)
    return fill(place(LEAF, at, deg, scale)), m


def grow(mask, r):
    """中の点から r より近い所まで広げる"""
    return distance(mask) < r


def distance(mask, lim=None):
    """mask の一番近い点までの距離（lim 画素より遠いものは lim。1 列ずつ、次に横へ）"""
    lim = int(np.ceil((lim or 0.08) * M / 2)) + 1
    d = np.full((M, M), lim, float)
    run = np.full(M, lim, float)
    for i in range(M):
        run = np.where(mask[i], 0, np.minimum(run + 1, lim)); d[i] = run
    run = np.full(M, lim, float)
    for i in range(M - 1, -1, -1):
        run = np.where(mask[i], 0, np.minimum(run + 1, lim)); d[i] = np.minimum(d[i], run)
    sq, best = d * d, d * d
    for k in range(1, lim + 1):
        best[:, k:] = np.minimum(best[:, k:], sq[:, :-k] + k * k)
        best[:, :-k] = np.minimum(best[:, :-k], sq[:, k:] + k * k)
    return np.minimum(np.sqrt(best), lim) * 2 / M


GAP = 0.016               # 重なる形の間に残す地の幅
art = np.zeros((M, M), bool)


def put(outline, inner=None):
    """前に重ねる: まわりに地の線を残して置く"""
    global art
    art &= ~grow(outline, GAP)
    art |= outline if inner is None else inner


# 左右の葉（奥）、真ん中の葉（手前）
for sx in (-1, 1):
    put(*leaf((sx * 0.10, -0.10), sx * 66, 0.84))
put(*leaf((0, -0.06), 0, 0.80))


def flower(at, deg, r):
    """花 1 輪: 3 つの花びらと、がくの線"""
    petals = np.zeros((M, M), bool)
    for a, k in ((0, 1.0), (48, 0.82), (-48, 0.82)):
        c = place([(0, 0.95 * r)], at, deg + a, 1.0)[0]
        petals |= (X - c[0]) ** 2 + (Y - c[1]) ** 2 < (k * 0.62 * r) ** 2
    petals |= fill(place([(-0.50 * r, 0.50 * r), (0, -0.25 * r), (0.50 * r, 0.50 * r), (0, 0.95 * r)], at, deg, 1.0))
    inner = petals & ~stroke(place([(-0.21 * r, 1.35 * r), (-0.15 * r, 0.55 * r)], at, deg, 1.0), 0.05 * r)
    inner &= ~stroke(place([(0.21 * r, 1.35 * r), (0.15 * r, 0.55 * r)], at, deg, 1.0), 0.05 * r)
    put(petals, inner)


def spray(path, n_pairs, r0):
    """花の房: 茎と、左右に開く花の組と、先の 1 輪"""
    path = smooth(path, 24)
    put(stroke(path, 0.014, 0.009))
    seg = np.r_[0, np.cumsum(np.hypot(*np.diff(path, axis=0).T))]
    for i in range(n_pairs + 1):
        f = (i + 0.62) / (n_pairs + 0.62)
        p = np.array([np.interp(f * seg[-1], seg, path[:, k]) for k in (0, 1)])
        q = np.array([np.interp((f - 0.04) * seg[-1], seg, path[:, k]) for k in (0, 1)])
        up = np.degrees(np.arctan2(-(p - q)[0], (p - q)[1]))
        r = r0 * (1 - 0.13 * i)
        if i == n_pairs:
            flower(p, up, r)
        else:
            for sg in (-1, 1):
                flower(p + place([(sg * 0.55 * r, 0)], (0, 0), up, 1.0)[0], up + sg * -58, r)


for sx in (-1, 1):
    spray([(sx * 0.07, 0.10), (sx * 0.22, 0.28), (sx * 0.40, 0.46), (sx * 0.53, 0.66)], 2, 0.088)
spray([(0, 0.10), (0, 0.36), (0, 0.62), (0, 0.86)], 3, 0.098)

print("塗られた割合", art.mean().round(4), "範囲 x", X[art].min().round(3), X[art].max().round(3), "y", Y[art].min().round(3), Y[art].max().round(3))
sdf = np.where(art, distance(~art), -distance(art))
sdf = sdf.reshape(N, SS, N, SS).mean((1, 3))
img = np.clip(np.round(sdf / RANGE * 127.5 + 127.5), 0, 255).astype(np.uint8)


def png(path, a):
    raw = b"".join(b"\0" + row.tobytes() for row in a)
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", a.shape[1], a.shape[0], 8, 0, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


here = os.path.dirname(os.path.abspath(__file__))
png(os.path.join(here, "..", "src", "data", "kiri.png"), img)
if len(sys.argv) > 1:
    png(sys.argv[1], (np.clip(sdf * N / 2 + 0.5, 0, 1) * 255).astype(np.uint8))
