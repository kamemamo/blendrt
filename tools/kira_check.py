"""細氷のきらめき（段階 76）の検証: make_kouchu_scene.py の check_kira を描いた生データ（--raw）を、きらめきの平均の
数値積分と比べる。

使い方: python3 tools/kira_check.py 生データ.raw [multi]
  multi: check_kira を multi で作ったもの（大きさと距離の違う点光源を 3 つ足したもの）

1 つずつのきらめきは画素より小さい光の点で、どこに出るかはばらばらだが、たくさん集めた明るさの平均は、向きのばらばらな
結晶が一様に散らした光 β·R(c)·E/(8π)（c は面への入射角の cos）になるはず。画素の光線ごとに、カメラから 1〜30 m の
区間で 1 cm ごとに足し、画像を横の帯に分けて、帯ごとの画素の和を比べる（帯の中のきらめきの数が多いほど、比は 1 に近づく）。
"""
import math
import sys

import numpy as np

W, H = 64, 256
beta = 0.3
LAMPS = [(np.array([0.0, 12.0, 3.0]), 1000.0)]
if len(sys.argv) > 2 and sys.argv[2] == "multi":
    LAMPS += [(np.array([4.0, 25.0, 4.0]), 500.0), (np.array([-3.0, 60.0, 2.0]), 2000.0), (np.array([-2.0, 8.0, 1.0]), 200.0)]
o = np.array([0.0, 0.0, 2.0])
pitch = math.radians(15.0)
fwd = np.array([0.0, math.cos(pitch), math.sin(pitch)])
up = np.array([0.0, -math.sin(pitch), math.cos(pitch)])
right = np.array([1.0, 0.0, 0.0])
tv = 12.0 / 30.0
th = tv * W / H


def fresnel(c, n=1.31):
    s2 = 1.0 - c * c
    ct = np.sqrt(np.maximum(1.0 - s2 / (n * n), 0.0))
    rs = (c - n * ct) / (c + n * ct)
    rp = (n * c - ct) / (n * c + ct)
    return 0.5 * (rs * rs + rp * rp)


t = np.arange(1.005, 30.0, 0.01)


def expected(px, py):
    d = fwd + ((px + 0.5) / W * 2 - 1) * th * right + (1 - (py + 0.5) / H * 2) * tv * up
    d /= np.linalg.norm(d)
    p = o + t[:, None] * d
    ok = (p[:, 2] > 0.0) & (p[:, 2] < 100.0)
    f = 0.0
    for L, I in LAMPS:
        dl = L - p
        r2 = (dl * dl).sum(1)
        ul = dl / np.sqrt(r2)[:, None]
        h = -d + ul
        h /= np.linalg.norm(h, axis=1)[:, None]
        c = np.clip((-d * h).sum(1), 0.0, 1.0)
        F = fresnel(c)
        R = 2 * F / (1 + F)
        f = f + beta * R / (8 * math.pi) * I / r2 * ok
    return f.sum() * 0.01


raw = np.fromfile(sys.argv[1], dtype=np.float32).reshape(H, W, 4)
# 画素の中を 2×2 で数える
ex = np.zeros((H, W))
for py in range(H):
    for px in range(W):
        ex[py, px] = np.mean([expected(px - 0.25 + a, py - 0.25 + b) for a in (0.0, 0.5) for b in (0.0, 0.5)])
g = raw[:, :, 0]
print("行の帯     描いた値の和  積分        比     帯の中で明るい画素（平均の 20 倍より上）の数")
for y0 in range(0, H, 32):
    e = ex[y0:y0 + 32].sum()
    s = g[y0:y0 + 32].sum()
    m = s / (32 * W)
    nb = int((g[y0:y0 + 32] > 20 * m).sum()) if m > 0 else 0
    print(f"{y0:3d}-{y0 + 31:3d}  {s:10.4e}  {e:10.4e}  {s / e if e > 0 else float('nan'):6.3f}  {nb}")
print(f"全体      {g.sum():10.4e}  {ex.sum():10.4e}  {g.sum() / ex.sum():6.3f}")
