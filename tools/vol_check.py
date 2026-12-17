"""場所で変わるボリューム（段階 81）の検証: scenes/make_vol_scene.py の absorb / emit / furnace を描いた絵を、
画素ごとの数値積分と比べる。

使い方:
  python3 tools/vol_check.py 描いた.raw absorb|emit|furnace [amp=3 period=0.1 power=8]

描いた.raw は CLI の --raw（128×128、RGBA の float32、上の行から）。デノイズなし・--rgb で描く。
absorb: exp(−∫σ dy)、emit: ∫σ dy、furnace: 1（立方体の外も 1）。
σ(x, y, z) = A · ((1 + sin(k·y + 2x + 3z)) / 2)^p は y について周期的なので、細かい刻みの台形の和でほぼ厳密に積分できる。
"""
import math
import sys

import numpy as np

path, mode = sys.argv[1], sys.argv[2]
opt = dict(a.split("=", 1) for a in sys.argv[3:] if "=" in a)
amp = float(opt.get("amp", 3.0))
period = float(opt.get("period", 0.1))
power = float(opt.get("power", 8.0))
W = H = 128
SCALE = 2.2

img = np.fromfile(path, np.float32).reshape(H, W, 4)[..., :3].astype(np.float64)

k = 2.0 * math.pi / period
y = np.linspace(-1.0, 1.0, 40001)
exp = np.zeros((H, W))
for j in range(H):
    z = (0.5 - (j + 0.5) / H) * SCALE
    for i in range(W):
        x = ((i + 0.5) / W - 0.5) * SCALE
        if mode == "furnace":
            exp[j, i] = 1.0
            continue
        if abs(x) >= 1.0 or abs(z) >= 1.0:
            exp[j, i] = 1.0 if mode == "absorb" else 0.0
            continue
        s = amp * ((1.0 + np.sin(k * y + 2.0 * x + 3.0 * z)) * 0.5) ** power
        I = np.trapezoid(s, y)
        exp[j, i] = math.exp(-I) if mode == "absorb" else I

got = img.mean(2)
print(f"{mode}: 全体の和 描いた {got.sum():.5e} 積分 {exp.sum():.5e} 比 {got.sum() / exp.sum():.4f}")
inside = np.zeros((H, W), bool)
for j in range(H):
    for i in range(W):
        x = ((i + 0.5) / W - 0.5) * SCALE
        z = (0.5 - (j + 0.5) / H) * SCALE
        inside[j, i] = abs(x) < 0.98 and abs(z) < 0.98
r = got[inside] / np.maximum(exp[inside], 1e-12)
print(f"立方体の中の画素: 比の平均 {r.mean():.4f}、比の中央値 {np.median(r):.4f}、画素ごとの比の標準偏差 {r.std():.4f}")
print("行の帯     描いた値の和  積分        比")
for b in range(0, H, 16):
    g, e = got[b:b + 16][inside[b:b + 16]].sum(), exp[b:b + 16][inside[b:b + 16]].sum()
    if e > 0:
        print(f"{b:3d}-{b + 15:3d}  {g:.4e}  {e:.4e}  {g / e:.4f}")
