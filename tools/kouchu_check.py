"""光柱（段階 74）の検証: make_kouchu_scene.py の check を描いた生データ（--raw）の画素を、同じ式の数値積分と比べる。

使い方: python3 tools/kouchu_check.py 生データ.raw [emit] [ext]
  emit: check_emit を描いたもの（光る板。放射強度が 1000 × |光の向きの y 成分|）
  ext:  結晶で弱まる光（段階 79）を使って描いたもの（make_kouchu_scene.py に noext を付けないもの）。カメラまでと、光源から
        結晶までの道で、板の影の面積 × 数 × 向きを変える割合（上下の面 |d.z| × 返す割合と、側面 1.470 × 厚さ 0.2 × 0.66 × 水平の成分）で弱める

画素の光線 o + t·d ごとに、層（0〜100 m）の中で β·R·D(h)/4 · I / r² を 1 cm ごとに足す（シェーダーの kouchu_f と同じ式）。
画素のフィルターで横ににじむので、行ごとに画素の値の和を、横に積分したものと比べる。
"""
import math
import sys

import numpy as np

W, H = 64, 256
EMIT = "emit" in sys.argv[2:]
EXT = "ext" in sys.argv[2:]
beta, sig = 0.3e-3, math.radians(1.0)
I = 1000.0
L = np.array([0.0, 200.0, 5.0])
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


def sig_ext(u):
    # 板の上下の面は返す割合 R、側面は 2° より大きく向きを変える割合 0.66（シェーダーの kouchu_ext）
    F = fresnel(np.maximum(np.abs(u[:, 2]), 1e-9))
    return beta * (np.abs(u[:, 2]) * 2 * F / (1 + F) + 1.470 * 0.2 * 0.66 * np.sqrt(np.maximum(1.0 - u[:, 2] ** 2, 0.0)))


def expected(px, py):
    d = fwd + ((px + 0.5) / W * 2 - 1) * th * right + (1 - (py + 0.5) / H * 2) * tv * up
    d /= np.linalg.norm(d)
    if d[2] > 0:
        tmax = (100.0 - o[2]) / d[2]
    else:
        tmax = (0.0 - o[2]) / d[2]
    tmax = min(tmax, 3000.0)
    t = np.arange(0.005, tmax, 0.01)
    p = o + t[:, None] * d
    dl = L - p
    r2 = (dl * dl).sum(1)
    ul = dl / np.sqrt(r2)[:, None]
    h = -d + ul
    h /= np.linalg.norm(h, axis=1)[:, None]
    h *= np.sign(h[:, 2])[:, None]
    c = np.abs((-d * h).sum(1))
    F = fresnel(c)
    R = 2 * F / (1 + F)
    a = np.arccos(np.clip(h[:, 2], -1, 1))
    s = np.sqrt(np.maximum(1 - h[:, 2] ** 2, 0))
    rr = np.where(a > 1e-4, a / np.maximum(s, 1e-12), 1.0)
    D = np.exp(-0.5 * a * a / sig**2) * rr / (2 * math.pi * sig**2)
    f = beta * R * D / 4 * I / r2
    if EXT:
        # 層の中（0〜100 m）で、カメラも光源も層の中にあるので、道の長さはそのまま t と r
        f = f * np.exp(-sig_ext(d[None, :]) * t - sig_ext(ul) * np.sqrt(r2))
    if EMIT:
        f = f * np.abs(ul[:, 1])
    return f.sum() * 0.01


def row_sum(py):
    # 行の画素の値の和 = 横に積分したもの（画素のフィルターの重みの和は 1 なので、横のにじみによらない）。
    # 光源のすぐ上と下では柱が画素よりずっと細い線になるので、真ん中（x = 32）の近くほど細かく刻む
    xs = np.concatenate([np.arange(16.0, 31.0, 0.05), np.arange(31.0, 31.9, 0.01), np.arange(31.9, 32.1, 0.0005),
                         np.arange(32.1, 33.0, 0.01), np.arange(33.0, 48.0, 0.05)])
    v = np.array([expected(x - 0.5, py) for x in xs])
    return np.trapezoid(v, xs)


raw = np.fromfile(sys.argv[1], dtype=np.float32).reshape(H, W, 4)
print("行   描いた値の和  積分        比   （行の画素の和。行 208 あたりが光源）")
for py in list(range(8, H, 24)) + [196, 204, 212, 220]:
    e = row_sum(py)
    g = raw[py, :, 0].sum()
    print(f"{py:3d}  {g:10.4e}  {e:10.4e}  {g / e if e > 0 else float('nan'):6.3f}")
