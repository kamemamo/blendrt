"""段階 108: 組み込みのレンズ（トリプレット・ペッツバール・単玉ソフト）を設計する道具。

ガラスの屈折率は Sellmeier の式から求め、曲率半径と間隔を最小二乗で動かして、狙いの収差になる形を探す。
使い方: python3 tools/lens_design.py [triplet|petzval|soft|glass]
出力は src/lens.rs の PRESETS に入れる表（曲率半径 間隔 ガラス 有効径、mm）。
"""
import sys

import numpy as np
from scipy.optimize import least_squares

# Schott の Sellmeier の係数（nd と アッベ数がカタログの値になることを glass で確かめる）
GLASS = {
    "N-BK7": ((1.03961212, 0.231792344, 1.01046945), (0.00600069867, 0.0200179144, 103.560653), 1.51680, 64.17),
    "N-K5": ((1.08511833, 0.199562005, 0.930511663), (0.00661099503, 0.024110866, 111.982777), 1.52249, 59.48),
    "N-SK16": ((1.34317774, 0.241144399, 0.994317969), (0.00704687339, 0.0229005, 92.7508526), 1.62041, 60.32),
    "F2": ((1.34533359, 0.209073176, 0.937357162), (0.00997743871, 0.0470450767, 111.886764), 1.62004, 36.37),
    "SF2": ((1.40301821, 0.231767504, 0.939056586), (0.0105795466, 0.0493226978, 112.405955), 1.64769, 33.85),
    "N-BAK4": ((1.28834642, 0.132817724, 0.945395373), (0.00779980626, 0.0315631177, 105.965875), 1.56883, 55.98),
}
LD, LF, LC, LG = 0.5875618, 0.4861327, 0.6562725, 0.4358343


def index(g, lam):
    if g is None:
        return 1.0
    b, c = GLASS[g][:2]
    l2 = lam * lam
    return np.sqrt(1 + sum(bi * l2 / (l2 - ci) for bi, ci in zip(b, c)))


def trace(sys_, o, d, lam):
    """sys_: (曲率, 次の面までの間隔, 後ろのガラス) の並び。最初の面の頂点が z = 0。外れた光線は nan"""
    z, n1 = 0.0, 1.0
    for c, t, g in sys_:
        n2 = index(g, lam)
        p = o + d * ((z - o[2]) / d[2])
        x, y = p[0], p[1]
        # 頂点を原点にした球面 c(x²+y²+z²) = 2z との交点
        F = c * (x * x + y * y)
        G = d[2] - c * (x * d[0] + y * d[1])
        with np.errstate(invalid="ignore"):
            s = F / (G + np.sqrt(G * G - c * F))
        p = p + d * s
        nrm = np.array([-c * p[0], -c * p[1], 1 - c * (p[2] - z)])
        ci = (d * nrm).sum(0)
        mu = n1 / n2
        with np.errstate(invalid="ignore"):
            ct = np.sqrt(1 - mu * mu * (1 - ci * ci))
        d = mu * d + (ct - mu * ci) * nrm
        o, n1 = p, n2
        z += t
    return o, d, z


def efl(sys_, lam=LD):
    h = 1e-4
    o, d, z = trace(sys_, np.array([[0.0], [h], [-1.0]]), np.array([[0.0], [0.0], [1.0]]), lam)
    f = -h * d[2, 0] / d[1, 0]
    return f, o[2, 0] - o[1, 0] * d[2, 0] / d[1, 0]


def disk(n):
    g = (np.arange(n) + 0.5) / n * 2 - 1
    x, y = np.meshgrid(g, g)
    k = (x * x + y * y <= 1) & (x > 0)
    return x[k], y[k]


PX, PY = disk(10)


def spot(sys_, ang, r_ep, z_ep, z_f, lam, px=PX, py=PY):
    """画角 ang（度）の平行光を入射瞳（半径 r_ep、位置 z_ep）いっぱいに入れたときの、フィルム z_f の上の点"""
    a = np.radians(ang)
    d = np.array([0.0, np.sin(a), np.cos(a)])[:, None] * np.ones_like(px)
    o = np.array([px * r_ep, py * r_ep, np.full_like(px, z_ep)])
    o = o - d * ((z_ep + 60) / d[2])
    o, d, _ = trace(sys_, o, d, lam)
    q = o + d * ((z_f - o[2]) / d[2])
    return q[0], q[1]


def ep_of(sys_, si):
    """絞り（面 si の位置）の入射瞳の z"""
    if si == 0:
        return 0.0
    lo = trace(sys_[:si], np.array([[0.0], [1e-3], [-1.0]]), np.array([[0.0], [0.0], [1.0]]), LD)
    lb = trace(sys_[:si], np.array([[0.0], [0.0], [-1.0]]), np.array([[0.0], [1e-3], [1.0]]), LD)
    zs = lo[2]
    ya = (lo[0] + lo[1] * ((zs - lo[0][2]) / lo[1][2]))[1, 0] / 1e-3
    yb = (lb[0] + lb[1] * ((zs - lb[0][2]) / lb[1][2]))[1, 0] / 1e-3
    # 高さ h・傾き u の光線の、絞りでの高さ = ya h + yb u = 0 になる h/u
    return -1.0 + yb / ya


class Design:
    def __init__(self, glasses, stop, x0, f, fno, fields, wts, zmin, zmax, pin=None):
        self.gl, self.stop, self.x0, self.f, self.fno = glasses, stop, np.array(x0, float), f, fno
        self.fields, self.wts, self.zmin, self.zmax, self.pin = fields, wts, zmin, zmax, pin

    def build(self, x):
        n = len(self.gl)
        c = list(x[:n] / 100)
        t = list(x[n:2 * n - 1])
        if self.stop is not None:
            c[self.stop] = 0.0
        return [(ci, ti, g) for ci, ti, g in zip(c, t + [0.0], self.gl)], x[2 * n - 1]

    def residual(self, x):
        s, dfoc = self.build(x)
        f, zf = efl(s)
        zf = zf + dfoc
        r = self.f / (2 * self.fno)
        ze = ep_of(s, self.stop)
        out = [(f - self.f) * 2]
        for a, w in zip(self.fields, self.wts):
            ref = None
            for lam, wl in ((LD, 1.0), (LF, 0.5), (LC, 0.5)):
                qx, qy = spot(s, a, r, ze, zf, lam)
                if ref is None:
                    ref = np.nanmean(qy)
                    out.append((ref - self.f * np.tan(np.radians(a))) * 0.05)
                e = np.concatenate([qx, qy - ref]) * w * wl * 100 / np.sqrt(len(PX))
                out += list(np.nan_to_num(e, nan=50.0))
        for t, lo, hi in zip(x[len(self.gl):2 * len(self.gl) - 1], self.zmin, self.zmax):
            out.append(20 * (min(t - lo, 0) + max(t - hi, 0)))
        if self.pin:
            out += self.pin(x, s, zf)
        return np.array(out, float)

    def solve(self, tries=10, seed=1):
        rng = np.random.default_rng(seed)
        best = None
        for k in range(tries):
            x = self.x0 * (1 + (0 if k == 0 else 0.25) * rng.standard_normal(len(self.x0)))
            try:
                r = least_squares(self.residual, x, max_nfev=150, x_scale=np.maximum(np.abs(self.x0), 0.1))
            except ValueError:
                continue
            if best is None or r.cost < best.cost:
                best = r
                print(f"# {k}: {r.cost:.4f}", file=sys.stderr)
        return best.x

    def report(self, x, open_fno=None):
        s, dfoc = self.build(x)
        f, zf = efl(s)
        print("f", f, "バックフォーカス", zf - sum(t for _, t, _ in s), "ピント", dfoc)
        r = f / (2 * (open_fno or self.fno))
        ze = ep_of(s, self.stop)
        for a in (0, 5, 8, 10, 12, 14):
            row = []
            for lam in (LD, LF, LC):
                qx, qy = spot(s, a, r, ze, zf + dfoc, lam)
                row.append(np.sqrt(np.nanmean(qx**2 + (qy - np.nanmean(qy))**2)))
            print(a, "度 RMS mm", np.round(row, 4))
        # 軸上の、瞳の高さごとの横収差と焦点の位置のずれ
        for h in (0.5, 0.7, 0.85, 1.0):
            o, d, _ = trace(s, np.array([[0.0], [h * r], [-60.0]]), np.array([[0.0], [0.0], [1.0]]), LD)
            print(f"瞳 {h}: 球面収差 {o[2,0]-o[1,0]*d[2,0]/d[1,0]-zf:+.3f} mm")
        for c, t, g in s:
            print(f"{0 if c == 0 else 1 / c:.4f} {t:.4f} {g or 1}")
        return s, zf + dfoc


def edge(x, s, zf, r, floor=1.0):
    """ガラスの縁の厚みが floor を下回らないようにする罰則"""
    out = []
    for i, (c, t, g) in enumerate(s[:-1]):
        c2 = s[i + 1][0]
        sag = lambda c: (1 - np.sqrt(max(1 - (c * r) ** 2, 0.01))) / c if abs(c) > 1e-9 else 0.0
        e = t - sag(c) + sag(c2)
        out.append(10 * min(e - (floor if g else 0.2), 0))
    return out


def lsa(s, zf, r, h):
    """瞳の高さ h（半径 r を 1）の光線が光軸を切る位置の、近軸の焦点からのずれ（mm。正なら過剰補正）"""
    o, d, _ = trace(s, np.array([[0.0], [h * r], [-60.0]]), np.array([[0.0], [0.0], [1.0]]), LD)
    return np.nan_to_num(o[2, 0] - o[1, 0] * d[2, 0] / d[1, 0] - zf, nan=-9.0)


# トリプレットの狙いの球面収差（瞳の縁で mm。瞳の高さの 2 乗に比例）。過剰補正なので、後ろの玉ボケの縁が明るくなる
TRI_SA = 1.2


def triplet():
    gl = ["N-SK16", None, "F2", None, None, "N-SK16", None]
    k = 100 / 50
    R = [22.01 * k, -435.8 * k, -22.21 * k, 20.29 * k, None, 79.68 * k, -18.40 * k]
    c = [0.0 if v is None else 100 / v for v in R]
    t = [3.26 * k, 6.0 * k, 1.0 * k, 1.0, 4.75 * k - 1, 2.95 * k]
    d = Design(gl, 4, c + t + [0.0], 100, 2.8, (0, 6, 10, 13), (0.25, 0.5, 0.5, 0.35),
               [6, 4, 2, 1, 4, 5], [11, 16, 3, 8, 16, 10],
               pin=lambda x, s, zf: edge(x, s, zf, 17.0)
               + [6 * (lsa(s, efl(s)[1], 100 / 5.6, h) - TRI_SA * h * h) for h in (0.5, 0.7, 0.85, 1.0)])
    return d, None


def petzval():
    gl = ["N-BK7", "F2", None, None, "N-BK7", "F2", None]
    R = [52, -40, 400, None, 60, -36, -150]
    c = [0.0 if v is None else 100 / v for v in R]
    t = [13, 3, 14, 22, 11, 3]
    d = Design(gl, 3, c + t + [0.0], 85, 2.0, (0, 4, 7), (1.0, 0.6, 0.35),
               [9, 2.5, 8, 14, 7, 2.5], [15, 4, 24, 34, 13, 4],
               pin=lambda x, s, zf: edge(x, s, zf, 19.0))
    return d, None


def soft():
    gl = [None, "F2", "N-SK16", None]
    c = [0.0, -100 / 24, -100 / 60, -100 / 19]
    t = [8, 2, 5]
    d = Design(gl, 0, c + t + [0.0], 75, 9.0, (0, 8, 14), (0.7, 1.0, 1.0),
               [6, 1.5, 3.5], [14, 2.5, 6],
               pin=lambda x, s, zf: edge(x, s, zf, 9.5))
    return d, 4.0


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "glass":
        for g, (_, _, nd0, v0) in GLASS.items():
            nd, nf, nc, ng = (index(g, l) for l in (LD, LF, LC, LG))
            v = (nd - 1) / (nf - nc)
            print(f"{g:8} nd {nd:.5f}（{nd0}） V {v:.2f}（{v0}） PgF {(ng - nf) / (nf - nc):.4f} 標準線 {0.6438 - 0.001682 * v:.4f}")
    else:
        d, op = globals()[what]()
        x = d.solve()
        d.report(x)
        if op:
            d.report(x, op)
