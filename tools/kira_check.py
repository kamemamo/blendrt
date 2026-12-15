"""細氷のきらめき（段階 76）の検証: make_kouchu_scene.py の check_kira を描いた生データ（--raw）を、きらめきの平均の
数値積分と比べる。

使い方: python3 tools/kira_check.py 生データ.raw [multi] [halo=表.bin] [ext]
  ext: 結晶で弱まる光（段階 79）を使って描いたもの（make_kouchu_scene.py に noext を付けないもの）。カメラまでと、灯から結晶までの道で、
       向きのばらばらな結晶の平均の影の面積 × 数 × 2° より大きく向きを変える割合（1.655 × 0.76 × β）で弱める
  multi: check_kira を multi で作ったもの（大きさと距離の違う点光源を 3 つ足したもの）
  halo: check_kira を halo で作ったもの（ハロのきらめき、段階 78）。表は tools/halo_check.py の説明のとおりに書き出したもの。
        平均に、結晶の中を通って曲がる光 1.655·β·P(θ, λ)·E（θ は曲がる角）を足し、色ごとに比べる。段階 80 から、きらめく距離
        （30 m）より遠い所の、灯のなめらかなハロも数える（層を出るか、数える距離 3000 m まで。灯に向けた等角の刻みで積分する）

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
HALO = None
for a in sys.argv[2:]:
    if a.startswith("halo="):
        HALO = np.fromfile(a[5:], dtype=np.float32)[:8 * 720].reshape(8, 720)
LAM = [612.0, 549.0, 465.0]
EXT = 1.655 * 0.76 * beta if "ext" in sys.argv[2:] else 0.0


def halo_r(cd, lam):
    th = np.clip(np.degrees(np.arccos(np.clip(cd, -1, 1))) / 0.25 - 0.5, 0, 719)
    b = np.minimum(th.astype(int), 718)
    fb = th - b
    x = min(max((lam - 400.0) * 7.0 / 300.0, 0.0), 7.0)
    l = min(int(x), 6)
    fl = x - l
    return (HALO[l, b] * (1 - fb) + HALO[l, b + 1] * fb) * (1 - fl) + (HALO[l + 1, b] * (1 - fb) + HALO[l + 1, b + 1] * fb) * fl


if "multi" in sys.argv[2:]:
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


def halo_int(d, a, b, L, I):
    """ハロの平均 1.655·β·P(θ, λ)·E を、光線の t = a〜b で積分する（色ごと）。灯のすぐそばを通る光線では 1/r² が鋭いので、
    灯に向けた等角の刻み（t = tl + dp·tan φ。dt / r² = dφ / dp）で数える"""
    if not b > a:
        return np.zeros(3)
    tl = float(np.dot(L - o, d))
    dp = max(float(np.linalg.norm(L - (o + tl * d))), 1e-4)
    pa, pb = math.atan((a - tl) / dp), math.atan((b - tl) / dp)
    n = 4000
    ph = pa + (np.arange(n) + 0.5) / n * (pb - pa)
    tt = tl + dp * np.tan(ph)
    p = o + tt[:, None] * d
    dl = L - p
    r = np.sqrt((dl * dl).sum(1))
    cd = ((dl / r[:, None]) * d).sum(1)
    tr = np.exp(-EXT * (tt + r))
    w = I * tr * (pb - pa) / n / dp
    return np.array([(1.655 * beta * halo_r(cd, LAM[k]) * w).sum() for k in range(3)])


def expected(px, py):
    d = fwd + ((px + 0.5) / W * 2 - 1) * th * right + (1 - (py + 0.5) / H * 2) * tv * up
    d /= np.linalg.norm(d)
    p = o + t[:, None] * d
    ok = (p[:, 2] > 0.0) & (p[:, 2] < 100.0)
    f = np.zeros((len(t), 3))
    for L, I in LAMPS:
        dl = L - p
        r2 = (dl * dl).sum(1)
        ul = dl / np.sqrt(r2)[:, None]
        h = -d + ul
        h /= np.linalg.norm(h, axis=1)[:, None]
        c = np.clip((-d * h).sum(1), 0.0, 1.0)
        F = fresnel(c)
        R = 2 * F / (1 + F)
        # 結晶で弱まる分（灯もカメラも層の中にあるので、道の長さはそのまま t と r）
        tr = np.exp(-EXT * (t + np.sqrt(r2)))
        f += (beta * R / (8 * math.pi) * I / r2 * ok * tr)[:, None]
    out = f.sum(0) * 0.01
    if HALO is not None:
        # 層（0〜100 m）の中で、1 m から、層を出るか数える距離の 3000 m まで（段階 80 から、きらめく距離 30 m より遠い所は
        # 灯のなめらかなハロで数える。平均は同じ）
        te = (100.0 - o[2]) / d[2] if d[2] > 0 else ((0.0 - o[2]) / d[2] if d[2] < 0 else 3000.0)
        for L, I in LAMPS:
            out = out + halo_int(d, 1.0, min(te, 3000.0), L, I)
    return out


raw = np.fromfile(sys.argv[1], dtype=np.float32).reshape(H, W, 4)
# 画素の中を 2×2 で数える
ex = np.zeros((H, W, 3))
for py in range(H):
    for px in range(W):
        ex[py, px] = np.mean([expected(px - 0.25 + a, py - 0.25 + b) for a in (0.0, 0.5) for b in (0.0, 0.5)], axis=0)
for k in (range(3) if HALO is not None else [0]):
    if HALO is not None:
        print("RGB"[k])
    g = raw[:, :, k]
    print("行の帯     描いた値の和  積分        比     帯の中で明るい画素（平均の 20 倍より上）の数")
    for y0 in range(0, H, 32):
        e = ex[y0:y0 + 32, :, k].sum()
        s = g[y0:y0 + 32].sum()
        m = s / (32 * W)
        nb = int((g[y0:y0 + 32] > 20 * m).sum()) if m > 0 else 0
        print(f"{y0:3d}-{y0 + 31:3d}  {s:10.4e}  {e:10.4e}  {s / e if e > 0 else float('nan'):6.3f}  {nb}")
    print(f"全体      {g.sum():10.4e}  {ex[..., k].sum():10.4e}  {g.sum() / ex[..., k].sum():6.3f}")
