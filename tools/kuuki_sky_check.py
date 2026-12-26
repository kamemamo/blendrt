"""空気（段階 97）の検証: 一様な空（放射輝度 1）だけの場面で、空気に散って視線に入る空の光を、1 回散乱の数値積分と比べる。

使い方: python3 tools/kuuki_sky_check.py 生データ.raw [見通し（km）]
場面: 地面なし。カメラは (0, 0, 2)、水平から 20° 上向き、焦点距離 30 mm、64×64。空気は気温 15 ℃・湿度 30%・乾いた空気の見通し 0.1 km（既定）・
層の上 100 m・半径 100 m。係数は kuuki_check.py と同じ（metal.rs の kuuki_uniforms とシェーダーの kuuki_sig の式）
"""
import math
import sys

import numpy as np

W = H = 64
TEMP, RH, VIS, TOP, RAD = 15.0, 0.30, 1000 * float(sys.argv[2] if len(sys.argv) > 2 else 0.1), 100.0, 100.0
br = 13.2e-6 * (520.0 / 550.0) ** 4.08 * (288.15 / (TEMP + 273.15))
dry = max(3.912 / VIS - br, 0.0)
f = ((1 - RH) / 0.6) ** -0.6 if RH > 0.4 else 1.0
g = 0.6 + 0.1 * (1 - 1 / f)
x = 550.0 / np.array([612.0, 549.0, 465.0])
sr, sa = br * x**4.08, 0.9 * dry * f * x**1.3
st = sr + sa + 0.1 * dry * x
cam = np.array([0.0, 0.0, 2.0])


def exit_len(p, d):
    """点 p から向き d に、空気（半径と層の上）を出るまでの長さ"""
    oc = p - cam
    b = (oc * d).sum(-1)
    t = -b + np.sqrt(np.maximum(b * b - (oc * oc).sum(-1) + RAD * RAD, 0.0))
    with np.errstate(divide="ignore"):
        th = np.where(d[..., 2] > 1e-9, (TOP - p[..., 2]) / np.maximum(d[..., 2], 1e-9), np.inf)
    return np.minimum(t, th)


# 球の上の向き（一様な升目）
nz, na = 200, 200
z = 1 - 2 * (np.arange(nz) + 0.5) / nz
a = 2 * math.pi * (np.arange(na) + 0.5) / na
zz, aa = np.meshgrid(z, a, indexing="ij")
r = np.sqrt(1 - zz**2)
om = np.stack([r * np.cos(aa), r * np.sin(aa), zz], -1).reshape(-1, 3)
dw = 4 * math.pi / len(om)


def expected(d):
    T = float(exit_len(cam[None], d[None])[0])
    n = 120
    t = (np.arange(n) + 0.5) * T / n
    c = om @ d
    hg = (1 - g * g) / (4 * math.pi * (1 + g * g - 2 * g * c) ** 1.5)
    s = np.exp(-st * T)
    for ti in t:
        l = exit_len(cam + d * ti, om)
        for k in range(3):
            s[k] += T / n * math.exp(-st[k] * ti) * dw * ((sr[k] * 3 / (16 * math.pi) * (1 + c * c) + sa[k] * hg) * np.exp(-st[k] * l)).sum()
    return s


raw = np.fromfile(sys.argv[1], dtype=np.float32).reshape(H, W, 4)[:, :, :3]
pitch, th = math.radians(20.0), 18.0 / 30.0
fwd, up = np.array([0, math.cos(pitch), math.sin(pitch)]), np.array([0, -math.sin(pitch), math.cos(pitch)])
print("画素         描いた値 / 数値積分（R G B）   積分の値")
for y0 in range(4, H, 11):
    for x0 in (4, 28, 52):
        e, m = np.zeros(3), raw[y0 : y0 + 8, x0 : x0 + 8].mean((0, 1))
        for q in (2, 6):
            for w in (2, 6):
                d = fwd + ((x0 + q) / W * 2 - 1) * th * np.array([1.0, 0, 0]) + (1 - (y0 + w) / H * 2) * th * up
                e += expected(d / np.linalg.norm(d)) / 4
        print(f"({x0:2d},{y0:2d})  ", (m / e).round(4), e.round(4))
