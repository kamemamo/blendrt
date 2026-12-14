"""空気の澄み具合（段階 77）の検証: make_kuuki_scene.py の check を描いた生データ（--raw）を、1 回散乱の数値積分と比べる。

使い方: python3 tools/kuuki_check.py 生データ.raw [emit]
  emit: check_emit を描いたもの（光る板。放射強度が 1000 × |光の向きの y 成分|）

画素の光線ごとに、空気（カメラから半径 100 m・高さ 100 m より下）の中で
  透過率(カメラ〜点) · 散乱係数 · 位相関数 · I / r² · 透過率(点〜光源)
を 2 cm ごとに足す（係数は metal.rs の kuuki_uniforms とシェーダーの kuuki_sig と同じ式。RGB は 612・549・465 nm）。
画素の中を 4×4 で数え、行の帯ごと・色ごとに画素の和を比べる（emit では、板そのものが写る 9×9 の画素を除く）。
"""
import math
import sys

import numpy as np

W, H = 64, 256
I = 1000.0
L = np.array([0.0, 30.0, 3.0])
o = np.array([0.0, 0.0, 2.0])
pitch = math.radians(15.0)
fwd = np.array([0.0, math.cos(pitch), math.sin(pitch)])
up = np.array([0.0, -math.sin(pitch), math.cos(pitch)])
right = np.array([1.0, 0.0, 0.0])
tv = 12.0 / 30.0
th = tv * W / H
EMIT = len(sys.argv) > 2 and sys.argv[2] == "emit"
import os
TEMP, RH, VIS, TOP, RAD = 15.0, 0.30, 2000.0, 100.0, float(os.environ.get("KUUKI_RAD", "100"))

br = 13.2e-6 * (520.0 / 550.0) ** 4.08 * (288.15 / (TEMP + 273.15))
dry = max(3.912 / VIS - br, 0.0)
f = ((1 - RH) / 0.6) ** -0.6 if RH > 0.4 else 1.0
g = 0.6 + 0.1 * (1 - 1 / f)
lam = np.array([612.0, 549.0, 465.0])
x = 550.0 / lam
sr = br * x ** 4.08
sa = 0.9 * dry * f * x ** 1.3
st = sr + sa + 0.1 * dry * x


def hg(c):
    d = 1 + g * g - 2 * g * c
    return (1 - g * g) / (4 * math.pi * d ** 1.5)


# 光線は空気の球（半径 100 m、カメラが中心）の中だけ。上の高さ 100 m には届かない
t = np.arange(0.01, RAD, 0.02)


def expected(px, py):
    d = fwd + ((px + 0.5) / W * 2 - 1) * th * right + (1 - (py + 0.5) / H * 2) * tv * up
    d /= np.linalg.norm(d)
    p = o + t[:, None] * d
    dl = L - p
    r = np.sqrt((dl * dl).sum(1))
    c = (dl / r[:, None]) @ d
    ph = sr[None, :] * (3 / (16 * math.pi)) * (1 + c * c)[:, None] + sa[None, :] * hg(c)[:, None]
    Ir = I * np.abs(dl[:, 1] / r) if EMIT else I
    v = np.exp(-st[None, :] * t[:, None]) * ph * (Ir / r ** 2)[:, None] * np.exp(-st[None, :] * r[:, None])
    return v.sum(0) * 0.02


raw = np.fromfile(sys.argv[1], dtype=np.float32).reshape(H, W, 4)[:, :, :3]
ex = np.zeros((H, W, 3))
for py in range(H):
    for px in range(W):
        ex[py, px] = np.mean([expected(px - 0.375 + a, py - 0.375 + b) for a in (0, 0.25, 0.5, 0.75) for b in (0, 0.25, 0.5, 0.75)], axis=0)
if EMIT:
    # 光る板そのものが写る所（いちばん明るい画素のまわり 9×9）は、両方から除く
    y, x = np.unravel_index(raw[:, :, 1].argmax(), raw.shape[:2])
    raw[y - 4:y + 5, x - 4:x + 5] = 0.0
    ex[y - 4:y + 5, x - 4:x + 5] = 0.0
print(f"散乱係数 550 nm: 分子 {br:.3e}, 粒 {0.9 * dry * f:.3e}, 見通し {3.912 / (br + 0.9 * dry * f + 0.1 * dry) / 1000:.2f} km, g {g:.3f}")
print("行の帯     比 R    比 G    比 B    （描いた画素の和 / 積分。行 196 あたりが光源）")
for y0 in range(0, H, 32):
    r = raw[y0:y0 + 32].sum((0, 1)) / ex[y0:y0 + 32].sum((0, 1))
    print(f"{y0:3d}-{y0 + 31:3d}  {r[0]:6.3f}  {r[1]:6.3f}  {r[2]:6.3f}")
r = raw.sum((0, 1)) / ex.sum((0, 1))
print(f"全体      {r[0]:6.3f}  {r[1]:6.3f}  {r[2]:6.3f}")
