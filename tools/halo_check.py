"""ハロ（段階 78）の検証: scenes/make_halo_scene.py の check・check_par を描いた生データと、nohalo で描いたものの差を、
表から出した値と比べる。

使い方:
  HALO_DUMP=halo.bin cargo test --release --lib halo::dump -- --ignored      （表を書き出す）
  python3 tools/halo_check.py halo.bin sun.raw a.raw b.raw [par]
  python3 tools/halo_check.py ext sun.raw sun_noext.raw      （結晶で弱まる光、段階 79）
    sun.raw: check_sun（太陽を画角 2° で見たもの、64×64）。円盤の画素の和から、太陽の放射照度を色ごとに出す（noext で描いたもの）
    a.raw / b.raw: check（par なら check_par）を、ハロありとなし（nohalo）で描いたもの（200×200、RGB、デノイズなし）

期待する値（画素の中の 4×4 の向きと、円盤の上の 16 点で平均する）:
  向きのばらばらな結晶: 1.655 × 量 × halo_r(θ, λ) × E × 弱まりを付けた層の中の長さ（λ は RGB の 612・549・465 nm）
  板: 1.470 × 量 × 厚さ × cos e × halo_p(n', Δφ)/2 × 高さのずれの正規分布 / cos（視線の高さ）× E × 弱まりを付けた層の中の長さ
  弱まりを付けた層の中の長さ: ∫ exp(−σ(視線)·t − σ(太陽)·太陽までの層の中の道) dt（σ は結晶の影の面積 × 数。シェーダーの kouchu_ext）
曲がる角（板では方位のずれ）の帯ごと・色ごとに、画素の和の比を出す。描いた絵は画素のフィルターで縁が隣の画素へにじむので、
帯は鋭い縁（22° と 46° のハロの内側、幻日の内側）をまたがないように区切る。
"""
import math
import sys

import numpy as np

EL = math.radians(20.0)
TOP, CAMZ = 50.0, 2.0
KIRA, DENS, THICK, TILT = 1e-3, 1e-3, 0.2, math.radians(0.5)

if sys.argv[1] == "ext":
    # 結晶で弱まる光（段階 79）: check_sun を、結晶で弱まる光ありとなし（noext）で描いたものの比を、画素ごとの
    # exp(−1.655 × 0.76 × 量 × 層の中の長さ)（層の中の長さ = (層の上 − カメラの高さ) / 視線の高さの sin）と比べる
    s1 = np.fromfile(sys.argv[2], dtype=np.float32).reshape(64, 64, 4)[..., :3].astype(np.float64)
    s0 = np.fromfile(sys.argv[3], dtype=np.float32).reshape(64, 64, 4)[..., :3].astype(np.float64)
    t = math.tan(math.radians(1.0))
    c = (np.arange(64) + 0.5) / 64 * 2.0 - 1.0
    x, y = np.meshgrid(c * t, -c * t)
    dz = (math.sin(EL) + y * math.cos(EL)) / np.sqrt(1 + x * x + y * y)
    tr = np.exp(-1.655 * 0.76 * KIRA * (TOP - CAMZ) / dz)
    for k in range(3):
        print(f"{'RGB'[k]}  描いた比 {s1[..., k].sum() / s0[..., k].sum():.5f}  期待 {(tr * s0[..., k]).sum() / s0[..., k].sum():.5f}")
    sys.exit(0)
tab_path, sun_path, a_path, b_path = sys.argv[1:5]
PAR = "par" in sys.argv[5:]
NT, NP, NA = 720, 251, 720
tab = np.fromfile(tab_path, dtype=np.float32)
rtab = tab[:8 * NT].reshape(8, NT)
ptab = tab[8 * NT:].reshape(NP, NA)
LAM = np.array([612.0, 549.0, 465.0])


def fresnel(c, n=1.31):
    c = np.clip(np.abs(c), 1e-9, 1.0)
    s2 = 1.0 - c * c
    ct = np.sqrt(np.maximum(1.0 - s2 / (n * n), 0.0))
    rs = (c - n * ct) / (c + n * ct)
    rp = (n * c - ct) / (n * c + ct)
    return 0.5 * (rs * rs + rp * rp)


def cam_dirs(n, half):
    t = math.tan(half)
    c = (np.arange(n) + 0.5) / n * 2.0 - 1.0
    x, y = np.meshgrid(c * t, -c * t)
    f = np.array([0.0, math.cos(EL), math.sin(EL)])
    r = np.array([1.0, 0.0, 0.0])
    u = np.array([0.0, -math.sin(EL), math.cos(EL)])
    d = f[None, None] + x[..., None] * r[None, None] + y[..., None] * u[None, None]
    return d / np.linalg.norm(d, axis=-1, keepdims=True), (2.0 * t / n) ** 2


def ice_n(l):
    return 1.3015 + 2859.0 / (l * l)


def halo_r(cd, lam):
    th = np.clip(np.degrees(np.arccos(np.clip(cd, -1, 1))) / 0.25 - 0.5, 0, NT - 1)
    b = np.minimum(th.astype(int), NT - 2)
    fb = th - b
    x = np.clip((lam - 400.0) * 7.0 / 300.0, 0, 7)
    l = min(int(x), 6)
    fl = x - l
    r0 = rtab[l, b] * (1 - fb) + rtab[l, b + 1] * fb
    r1 = rtab[l + 1, b] * (1 - fb) + rtab[l + 1, b + 1] * fb
    return r0 * (1 - fl) + r1 * fl


def halo_p(np_, da):
    x = np.clip((np_ - 1.30) * 250.0, 0, NP - 1)
    r = np.minimum(x.astype(int), NP - 2)
    fr = x - r
    a = np.clip(np.degrees(da) / 0.25 - 0.5, 0, NA - 1)
    b = np.minimum(a.astype(int), NA - 2)
    fa = a - b
    p0 = ptab[r, b] * (1 - fa) + ptab[r, b + 1] * fa
    p1 = ptab[r + 1, b] * (1 - fa) + ptab[r + 1, b + 1] * fa
    return p0 * (1 - fr) + p1 * fr


# 太陽の放射照度（円盤のまわりの空を引く）
sun = np.fromfile(sun_path, dtype=np.float32).reshape(64, 64, 4)[..., :3].astype(np.float64)
_, pix_sun = cam_dirs(64, math.radians(1.0))
bg = np.median(sun[:6].reshape(-1, 3), axis=0)
E = ((sun - bg).clip(0) * pix_sun).sum((0, 1))
# 円盤の半径（Blender の Sky Texture の既定の太陽の大きさ 0.545° の半分）
half = math.radians(0.545 / 2.0)
print(f"太陽の放射照度 RGB {E.round(4)}、円盤の半径 {math.degrees(half):.3f}°")

a = np.fromfile(a_path, dtype=np.float32).reshape(200, 200, 4)[..., :3].astype(np.float64)
b = np.fromfile(b_path, dtype=np.float32).reshape(200, 200, 4)[..., :3].astype(np.float64)
diff = a - b
d, _ = cam_dirs(200, math.radians(50.0))
# 期待の値は、画素の中を 4×4 に分けた向きで出して平均する
SUB = 4
dh, _ = cam_dirs(200 * SUB, math.radians(50.0))
# 層の中の長さ（下を向く光線は、層の下の高さ 0 まで）
ln = np.where(dh[..., 2] > 0.0, (TOP - CAMZ) / np.maximum(dh[..., 2], 1e-6), CAMZ / np.maximum(-dh[..., 2], 1e-6))
ln = np.minimum(ln, 3000.0)


def ext(dz):
    """結晶で光が弱まる係数（シェーダーの kouchu_ext。影の面積 × 数 × 2° より大きく向きを変える割合）"""
    if not PAR:
        return 1.655 * 0.76 * KIRA + 0.0 * dz
    F = fresnel(dz)
    return DENS * (np.abs(dz) * 2 * F / (1 + F) + 1.470 * THICK * 0.66 * np.sqrt(np.maximum(1.0 - dz * dz, 0.0)))


def span(w):
    """視線の上の ∫ exp(−σc·t − σm·(TOP − z(t)) / w.z) dt（z(t) = CAMZ + t·dz）"""
    dz = dh[..., 2]
    sm = ext(w[2])
    k = ext(dz) - sm * dz / w[2]
    a = math.exp(-sm * (TOP - CAMZ) / w[2])
    kl = k * ln
    return a * np.where(np.abs(kl) > 1e-6, -np.expm1(-kl) / np.where(k == 0, 1.0, k), ln)
m = np.array([0.0, math.cos(EL), math.sin(EL)])
# 円盤の上の点
rng = np.random.default_rng(1)
K = 16
uu = rng.random((K, 2))
cz = 1 - uu[:, 0] * (1 - math.cos(half))
sz = np.sqrt(1 - cz * cz)
ph = 2 * math.pi * uu[:, 1]
bt = np.array([1.0, 0.0, 0.0])
bb = np.cross(m, bt)
ws = bt[None] * (sz * np.cos(ph))[:, None] + bb[None] * (sz * np.sin(ph))[:, None] + m[None] * cz[:, None]
exh = np.zeros(dh.shape)
for w in ws:
    sp = span(w)
    if not PAR:
        cd = (dh * w).sum(-1)
        for c in range(3):
            exh[..., c] += 1.655 * KIRA * halo_r(cd, LAM[c]) * E[c] * sp
    else:
        se, sv = w[2], dh[..., 2]
        ce, cv = math.sqrt(1 - se * se), np.sqrt(1 - sv * sv)
        sg = TILT * (0.4 + 0.4 * abs(se))
        z = (np.arcsin(sv) - math.asin(se)) / sg
        da = np.arccos(np.clip((dh[..., 0] * w[0] + dh[..., 1] * w[1]) / (ce * cv), -1, 1))
        k = 1.470 * DENS * THICK * ce * 0.5 * np.exp(-0.5 * z * z) / (math.sqrt(2 * math.pi) * sg * cv) * (np.abs(z) < 6)
        for c in range(3):
            n = ice_n(LAM[c])
            exh[..., c] += k * halo_p(np.full_like(da, math.sqrt(n * n - se * se) / ce), da) * E[c] * sp
ex = exh.reshape(200, SUB, 200, SUB, 3).mean((1, 3)) / K

if not PAR:
    key = np.degrees(np.arccos(np.clip((d * m).sum(-1), -1, 1)))
    bands = [(2, 21), (21, 23), (23, 26), (26, 35), (35, 44), (44, 47), (47, 55)]
    print("曲がる角の帯   比 R    比 G    比 B    （描いた差の和 / 期待の和）")
else:
    hd = d[..., :2] / np.linalg.norm(d[..., :2], axis=-1, keepdims=True)
    key = np.degrees(np.arccos(np.clip(hd[..., 1], -1, 1)))
    # 太陽と同じ高さの帯（±2°）だけ
    hz = np.abs(np.degrees(np.arcsin(d[..., 2])) - 20.0) < 2.0
    key = np.where(hz, key, -1)
    bands = [(2, 21), (21, 23), (23, 28), (28, 35), (35, 50)]
    print("方位のずれの帯   比 R    比 G    比 B    （太陽の高さ ±2° の画素。描いた差の和 / 期待の和）")
for lo, hi in bands:
    sel = (key >= lo) & (key < hi)
    r = diff[sel].sum(0) / np.maximum(ex[sel].sum(0), 1e-30)
    print(f"  {lo:3d}-{hi:3d}°     {r[0]:6.3f}  {r[1]:6.3f}  {r[2]:6.3f}   （画素 {sel.sum()}、期待の和 G {ex[sel, 1].sum():.4g}）")
