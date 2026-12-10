# スペクトルレンダリング（段階 32・35）の表 src/shaders/spectral.metal を作る。
#
# シェーダーが運ぶのは「D65 の白を 1 とした、波長ごとの相対の放射輝度」v(λ) = L(λ) / d(λ)（d は、∫ ȳ d dλ = 1 の D65）。
# 平らな v = 1 は D65 の白で、ちょうど RGB (1, 1, 1) になる。v を線形 sRGB に戻すのは
#   RGB = (1/340) ∫ v(λ) w(λ) dλ、 w(λ) = 340 · k · d(λ) · (XYZ → 線形 sRGB) · (x̄, ȳ, z̄)(λ)
# （等色関数は CIE 1931 の 5 nm の表。380〜720 nm で切る分と丸めの分を k ≈ 1 で直し、白をちょうど (1, 1, 1) にする）。
#
# RGB (r, g, b) → スペクトルは r·B_r(λ) + g·B_g(λ) + b·B_b(λ)（Mallett & Yuksel 2019 の形）。基底は
#   - 0 ≤ B_c(λ) ≤ 1、B_r + B_g + B_b = 1（白は平らな 1、どの色も反射率が 1 を超えない）
#   - B_c を上の w で RGB に戻すと、ちょうど c の単位ベクトル
# を満たし、波長について一番なめらかなもの（隣り合う値の差の 2 乗の和が最小）を ADMM で求める。
#
# 素材の分光反射率（段階 35）は、下の shapes() の曲線 s(λ)（素材の特徴から作った形。測定値ではない）に、基底の和を掛けて
#   ρ(λ) = s(λ) Σ_j B_j(λ) (N c)_j、 N = [ (1/340) ∫ w_i s B_j dλ ]⁻¹
# とする。D65 の下で見ると、どの色 c でもちょうど RGB c になる。
#
# 箔の金属（段階 41）は、金・銀・銅の屈折率 n・消衰係数 k の測定値（Johnson & Christy 1972, Phys. Rev. B 6, 4370。
# refractiveindex.info の表から書き写した）を 5 nm ごとに線形補間する。RGB で描くときの F0 と F82 は、同じ値から求めた
# 反射率のスペクトルを D65 の下で RGB に戻したもの。
#
# 使い方: Blender の Python（numpy が要る）で  python3 tools/spectral_basis.py > src/shaders/spectral.metal
import os
import re
import sys

import numpy as np

here = os.path.dirname(os.path.abspath(__file__))
L0, L1, STEP = 380.0, 720.0, 5.0
N = int((L1 - L0) / STEP) + 1          # 表の点の数（69）
nodes = L0 + STEP * np.arange(N)
nodes10 = L0 + 10.0 * np.arange(35)

# CIE 1931 の等色関数（5 nm。nodes.rs の表）
src = open(os.path.join(here, "../src/scene/nodes.rs")).read().split("CIE_COLOR_MATCH: [[f32; 3]; 81] = [")[1].split("];")[0]
CMF = np.array([float(v) for v in re.findall(r"\d+\.\d+|\d+\.", src)]).reshape(-1, 3)[:N]
# CIE 標準イルミナント D65（380〜720 nm、10 nm。間は直線で補間する）
D65 = np.array([
    49.9755, 54.6482, 82.7549, 91.486, 93.4318, 86.6823, 104.865, 117.008, 117.812, 114.861, 115.923, 108.811,
    109.354, 107.802, 104.79, 107.689, 104.405, 104.046, 100.0, 96.3342, 95.788, 88.6856, 90.0062, 89.5991,
    87.6987, 83.2886, 83.6992, 80.0268, 80.2146, 82.2778, 78.2842, 69.7213, 71.6091, 74.349, 61.604])
# 大気の外の太陽の分光放射照度（W/m²/µm、10 nm）。Thekaekara 1971 の表の細かい形に、Multiple Scattering の空の
# モデル（Blender）が持つ 490・560・630 nm の値との比（間は直線、外は端の値）を掛けて、緑〜赤の低さを直す。
# 照度は 135 klx、相関色温度は 6030 K（いまの測定値は 133 klx・5900〜6000 K ほど）
SUN = np.array([
    1120, 1098, 1429, 1751, 1747, 1639, 1810, 2006, 2066, 2033, 2074, 1950, 1942, 1882, 1833, 1842, 1783, 1725, 1695,
    1712, 1715, 1700, 1666, 1635, 1602, 1570, 1544, 1511, 1486, 1456, 1427, 1402, 1369, 1344, 1314], float)
SUN *= np.interp(nodes10, [490, 560, 630], np.array([1986, 1828, 1679]) / np.interp([490, 560, 630], nodes10, SUN)) * 1e-3
M = np.array([[3.2409699, -1.5373832, -0.49861076], [-0.96924364, 1.8759675, 0.04155506], [0.05563008, -0.20397696, 1.0569715]])


def sig(l, m, s):
    return 1.0 / (1.0 + np.exp(-(l - m) / s))


def gau(l, m, s):
    return np.exp(-0.5 * ((l - m) / s) ** 2)


def shapes(l):
    """素材の分光反射率の形（測定値ではない。素材に共通する特徴から作った曲線）"""
    return [
        ("和紙", 0.88 - 0.38 * np.exp(-(l - 380) / 70)),        # 楮の紙: 長い波長では平ら、リグニンなどで青と紫が下がる
        ("い草", 0.19 + 0.36 * sig(l, 505, 24) + 0.02 * gau(l, 550, 22) - 0.07 * gau(l, 676, 14)),
        # 干した草: 青で低く赤へ上がり、残った葉緑素で 550 nm の小さな山と 676 nm の谷
        ("木", 0.10 + 0.52 * sig(l, 545, 70)),                   # 杉・檜: 青から赤へなだらかに上がる
        ("土", 0.30 + 0.27 * sig(l, 530, 22) + 0.08 * np.clip((l - 560) / 160, 0, None) + 0.03 * gau(l, 450, 20) - 0.02 * gau(l, 660, 30)),
        # 黄土・土壁: 鉄の酸化物（針鉄鉱）で 500〜580 nm に急な上がり、450 nm の肩、660 nm の浅い谷
        ("苔・葉", 0.075 + 0.12 * gau(l, 555, 30) + 0.08 * sig(l, 585, 12) - 0.07 * gau(l, 676, 16) + 0.35 * sig(l, 712, 9)),
        # 生の葉: 葉緑素で 553 nm の山と 676 nm の谷、700 nm からの急な上がり（レッドエッジ）
    ]


fine = np.linspace(L0, L1, 34001)       # 0.01 nm 刻みで積分する
dl = fine[1] - fine[0]
tw = np.full(fine.size, dl); tw[0] = tw[-1] = dl / 2   # 台形則の重み
SPAN = L1 - L0


def lerp(nd, v):
    return np.stack([np.interp(fine, nd, v[:, k]) for k in range(v.shape[1])], -1) if v.ndim == 2 else np.interp(fine, nd, v)


cmf_rgb = CMF @ M.T                      # 表の点での線形 sRGB の等色関数（負もそのまま）
d65 = D65 / ((np.interp(fine, nodes10, D65) * lerp(nodes, CMF[:, 1]) * tw).sum())   # ∫ ȳ d = 1
d = lerp(nodes10, d65)
w_raw = lerp(nodes, cmf_rgb) * d[:, None] * SPAN
kw = 1.0 / ((w_raw * tw[:, None]).sum(0) / SPAN)       # 平らな 1 → (1, 1, 1)
w = w_raw * kw


def to_rgb(v):
    return (v[:, None] * w * tw[:, None]).sum(0) / SPAN


def basis():
    # 折れ線の基底 hat_j（表の点 j で 1）と w_k の積分 / (L1 − L0)
    hat = np.clip(1.0 - np.abs((fine[:, None] - nodes[None, :]) / STEP), 0.0, None)   # (fine, N)
    A = (hat * tw[:, None]).T @ w / SPAN     # (N, 3): A[j, k] = ∫ hat_j w_k / 340
    nv = 3 * N                               # 変数 x = [B_r(0..N), B_g, B_b]
    rows, rhs = [], []
    for j in range(N):                       # 和が 1
        r = np.zeros(nv); r[j] = r[N + j] = r[2 * N + j] = 1.0
        rows.append(r); rhs.append(1.0)
    for c in range(2):                       # B_r, B_g を RGB に戻すと単位ベクトル（B_b は和から決まる）
        for k in range(3):
            r = np.zeros(nv); r[c * N:(c + 1) * N] = A[:, k]
            rows.append(r); rhs.append(1.0 if c == k else 0.0)
    E = np.array(rows); e = np.array(rhs)
    D = np.diff(np.eye(N), axis=0)
    Q = np.kron(np.eye(3), D.T @ D) + 1e-9 * np.eye(nv)
    rho = 1.0
    K = np.block([[Q + rho * np.eye(nv), E.T], [E, np.zeros((E.shape[0], E.shape[0]))]])
    Kinv = np.linalg.inv(K)
    x = np.full(nv, 1.0 / 3.0); z = x.copy(); u = np.zeros(nv)
    for it in range(200000):
        x = (Kinv @ np.concatenate([rho * (z - u), e]))[:nv]
        z_old = z
        z = np.clip(x + u, 0.0, 1.0)
        u += x - z
        if it % 1000 == 0 and np.abs(x - z).max() < 1e-10 and rho * np.abs(z - z_old).max() < 1e-10:
            break
    print("反復", it, file=sys.stderr)
    return z.reshape(3, N).T                 # (N, 3) 表の点ごとの (B_r, B_g, B_b)


B = np.round(basis(), 6)
Bf = lerp(nodes, B)                          # (fine, 3)
print("基底の最小・最大・和の誤差", B.min(), B.max(), np.abs(B.sum(1) - 1).max(), file=sys.stderr)
print("基底を RGB に戻した値（行 = 基底）\n", np.array([to_rgb(Bf[:, c]) for c in range(3)]).round(6), file=sys.stderr)
print("w の正規化 k", kw, file=sys.stderr)
S = shapes(nodes)
inv = []
for name, s in S:
    sf = lerp(nodes, s)
    inv.append(np.linalg.inv(np.array([to_rgb(sf * Bf[:, j]) for j in range(3)]).T))   # N[i][j]
    print(name, "そのままの RGB", to_rgb(sf).round(4), file=sys.stderr)


def f3(v, n=6):
    return "float3(" + ", ".join(f"{x:.{n}f}f" for x in v) + ")"


def f1(v, n=7):
    return ",\n    ".join(", ".join(f"{x:.{n}f}f" for x in v[i:i + 8]) for i in range(0, len(v), 8))


print("// スペクトルレンダリングの表。tools/spectral_basis.py で作ったもの（手で直さない）。380〜720 nm")
print("// RGB → スペクトルの基底 (B_r, B_g, B_b)。5 nm ごと")
print(f"constant float3 WL_BASIS[{N}] = {{\n    " + ",\n    ".join(f3(v) for v in B) + "\n};")
print("// CIE 1931 の等色関数を線形 sRGB にしたもの × 340 × k（負もそのまま）。5 nm ごと")
print(f"constant float3 WL_CMF[{N}] = {{\n    " + ",\n    ".join(f3(v, 5) for v in cmf_rgb * kw * SPAN) + "\n};")
print("// D65（∫ ȳ d dλ = 1）と、大気の外の太陽の分光放射照度（W/m²/nm）。10 nm ごと")
print(f"constant float WL_D65[35] = {{\n    {f1(d65, 9)}\n}};")
print(f"constant float WL_SUN[35] = {{\n    {f1(SUN, 6)}\n}};")
# CIE 1951 の暗所視の分光視感効率 V'(λ)（段階 37 の夜の目）
ROD = np.array([
    0.000589, 0.001108, 0.002209, 0.00453, 0.00929, 0.01852, 0.03484, 0.0604,
    0.0966, 0.1436, 0.1998, 0.2625, 0.3281, 0.3931, 0.455, 0.513,
    0.567, 0.62, 0.676, 0.734, 0.793, 0.851, 0.904, 0.949,
    0.982, 0.998, 0.997, 0.975, 0.935, 0.88, 0.811, 0.733,
    0.65, 0.564, 0.481, 0.402, 0.3288, 0.2639, 0.2076, 0.1602,
    0.1212, 0.0899, 0.0655, 0.0469, 0.03315, 0.02312, 0.01593, 0.01088,
    0.00737, 0.00497, 0.003335, 0.002235, 0.001497, 0.001005, 0.000677, 0.000459,
    0.0003129, 0.0002146, 0.000148, 0.0001026, 7.15e-05, 5.02e-05, 3.533e-05, 2.501e-05,
    1.78e-05, 1.273e-05, 9.14e-06, 6.57e-06, 4.78e-06])
print("// 桿体の感度: CIE 1951 の暗所視の分光視感効率 V'(λ) × 1700 / 683。5 nm ごと")
print(f"constant float WL_ROD[{N}] = {{\n    {f1(ROD * 1700 / 683)}\n}};")
print("// 素材の分光反射率の形 s(λ)（" + "・".join(n for n, _ in S) + "）。5 nm ごと")
print(f"#define WL_NSHAPE {len(S)}")
print(f"constant float WL_SHAPE[{len(S) * N}] = {{\n    " + ",\n    ".join(f1(s) for _, s in S) + "\n};")
print("// D65 の下で RGB がそのままの値になるように、基底に掛ける行列 N（列ごと）")
print(f"constant float3x3 WL_SHAPE_INV[{len(S)}] = {{\n    " + ",\n    ".join("float3x3(" + ", ".join(f3(m[:, j]) for j in range(3)) + ")" for m in inv) + "\n};")

# 箔の金属（段階 41）: 波長（nm）と、金・銀・銅の (n, k)
JC_L = np.array([367.9, 381.5, 397.4, 413.3, 430.5, 450.9, 471.4, 495.9, 520.9, 548.6, 582.1, 616.8, 659.5, 704.5, 756.0])
JC = [
    ("金", [1.48, 1.46, 1.47, 1.46, 1.45, 1.38, 1.31, 1.04, 0.62, 0.43, 0.29, 0.21, 0.14, 0.13, 0.14],
     [1.895, 1.933, 1.952, 1.958, 1.948, 1.914, 1.849, 1.833, 2.081, 2.455, 2.863, 3.272, 3.697, 4.103, 4.542]),
    ("銀", [0.07, 0.05, 0.05, 0.05, 0.04, 0.04, 0.05, 0.05, 0.05, 0.06, 0.05, 0.06, 0.05, 0.04, 0.03],
     [1.657, 1.864, 2.070, 2.275, 2.462, 2.657, 2.869, 3.093, 3.324, 3.586, 3.858, 4.152, 4.483, 4.838, 5.242]),
    ("銅", [1.36, 1.33, 1.32, 1.28, 1.25, 1.24, 1.25, 1.22, 1.18, 1.02, 0.70, 0.30, 0.22, 0.21, 0.24],
     [1.975, 2.045, 2.116, 2.207, 2.305, 2.397, 2.483, 2.564, 2.608, 2.577, 2.704, 3.205, 3.747, 4.205, 4.665]),
]


def conductor(n, k, c):
    """空気の中の導体の反射率（偏りのない光。c は入射角の余弦）"""
    m = n + 1j * k
    ct = np.sqrt(1 - (1 - c * c) / (m * m))
    return (np.abs((c - m * ct) / (c + m * ct)) ** 2 + np.abs((m * c - ct) / (m * c + ct)) ** 2) / 2


nk = [(name, np.interp(nodes, JC_L, n), np.interp(nodes, JC_L, k)) for name, n, k in JC]
f0 = [to_rgb(lerp(nodes, conductor(n, k, 1.0))) for _, n, k in nk]
f82 = [to_rgb(lerp(nodes, conductor(n, k, 1.0 / 7.0))) for _, n, k in nk]
tint = [f / (a + (1 - a) * (6.0 / 7.0) ** 5) for f, a in zip(f82, f0)]
for (name, _, _), a, b, c in zip(nk, f0, f82, tint):
    print(name, "F0", a.round(4), "F82", b.round(4), "F82 ティント", c.round(4), file=sys.stderr)
print("// 箔の金属（段階 41。金・銀・銅）の屈折率 n と消衰係数 k（Johnson & Christy 1972）。5 nm ごと")
print(f"constant float2 WL_METAL[{len(nk) * N}] = {{\n    " + ",\n    ".join(
    ", ".join(f"float2({a:.4f}f, {b:.4f}f)" for a, b in zip(n[i:i + 4], k[i:i + 4])) for _, n, k in nk for i in range(0, N, 4)) + "\n};")
print("// 同じ金属の、D65 の下での RGB の F0 と F82 ティント（スペクトルで描かないとき）")
print("constant float3 METAL_F0[3] = {" + ", ".join(f3(v, 4) for v in f0) + "};")
print("constant float3 METAL_F82[3] = {" + ", ".join(f3(np.minimum(v, 1.0), 4) for v in tint) + "};")
